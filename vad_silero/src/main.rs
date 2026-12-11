//! Add-on Home Assistant : détection de parole avec Silero VAD.
//!
//! Capture le micro avec `parec` (PulseAudio du Supervisor), calcule une
//! probabilité de parole par trame de 32 ms, puis publie un capteur binaire
//! (par défaut `binary_sensor.parole_detectee`) via l'API REST de Home Assistant.
//! Aucun audio n'est enregistré ni envoyé : seul l'état on/off sort du conteneur.

mod detector;
mod ha;

use detector::{Config, Detector};
use serde_json::Value;
use std::error::Error;
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};
use voice_activity_detector::VoiceActivityDetector;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const OPTIONS_PATH: &str = "/data/options.json";
const SUPERVISOR: &str = "supervisor:80";
const SAMPLE_RATE: u32 = 16_000;
/// Taille de trame imposée par Silero à 16 kHz.
const CHUNK: usize = 512;
/// Un état écrit par l'API disparaît au redémarrage de Home Assistant :
/// on le republie périodiquement.
const HEARTBEAT: Duration = Duration::from_secs(300);
const RETRY: Duration = Duration::from_secs(5);

struct Options {
    entity_id: String,
    threshold: f32,
    min_silence_ms: u32,
    window_s: f32,
    min_speech_s: f32,
    device: Option<String>,
    debug: bool,
}

impl Options {
    fn load(path: &str) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("lecture de {path} : {e}"))?;
        let v: Value = serde_json::from_str(&text)?;
        let num = |key: &str| -> Result<f64> {
            v.get(key)
                .and_then(Value::as_f64)
                .ok_or_else(|| format!("option « {key} » manquante ou non numérique").into())
        };
        let opts = Options {
            entity_id: v
                .get("entity_id")
                .and_then(Value::as_str)
                .unwrap_or("binary_sensor.parole_detectee")
                .to_string(),
            threshold: num("threshold")? as f32,
            min_silence_ms: num("min_silence_ms")? as u32,
            window_s: num("window_s")? as f32,
            min_speech_s: num("min_speech_s")? as f32,
            device: v
                .get("device")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(String::from),
            debug: v.get("debug").and_then(Value::as_bool).unwrap_or(false),
        };
        if opts.min_speech_s > opts.window_s {
            return Err(format!(
                "min_speech_s ({}) doit être inférieur ou égal à window_s ({})",
                opts.min_speech_s, opts.window_s
            )
            .into());
        }
        Ok(opts)
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("[vad] erreur fatale : {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let opts = Options::load(OPTIONS_PATH)?;
    let token = std::env::var("SUPERVISOR_TOKEN")
        .map_err(|_| "SUPERVISOR_TOKEN absent (homeassistant_api: true requis)")?;
    eprintln!(
        "[vad] seuil {} ; silence {} ms ; fenêtre {} s ; parole minimale {} s ; entité {}",
        opts.threshold, opts.min_silence_ms, opts.window_s, opts.min_speech_s, opts.entity_id
    );

    let mut vad = VoiceActivityDetector::builder()
        .sample_rate(SAMPLE_RATE)
        .chunk_size(CHUNK)
        .build()
        .map_err(|e| format!("initialisation de Silero VAD : {e}"))?;
    let mut det = Detector::new(&Config {
        threshold: opts.threshold,
        min_silence_ms: opts.min_silence_ms,
        window_s: opts.window_s,
        min_speech_s: opts.min_speech_s,
    });

    let tx = spawn_publisher(token, opts.entity_id.clone());
    publish(&tx, &det);

    loop {
        match capture(&opts, &mut vad, &mut det, &tx) {
            Ok(()) => eprintln!("[vad] parec s'est arrêté ; relance dans 5 s"),
            Err(e) => eprintln!("[vad] erreur de capture : {e} ; relance dans 5 s"),
        }
        vad.reset();
        thread::sleep(RETRY);
    }
}

/// Publie hors du fil audio, pour qu'une API lente ne fasse pas perdre de trames.
fn spawn_publisher(token: String, entity_id: String) -> Sender<String> {
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        for body in rx {
            match ha::post_state(SUPERVISOR, &token, &entity_id, &body) {
                Ok(200 | 201) => {}
                Ok(code) => eprintln!("[vad] Home Assistant a répondu {code}"),
                Err(e) => eprintln!("[vad] publication impossible : {e}"),
            }
        }
    });
    tx
}

/// Heure UTC « HH:MM:SS » (le conteneur n'a pas de fuseau ; Paris = UTC+1 l'hiver).
fn utc_hms() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        % 86_400;
    format!("{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

fn publish(tx: &Sender<String>, det: &Detector) {
    let _ = tx.send(ha::state_body(det.present(), det.speech_seconds()));
}

fn capture(
    opts: &Options,
    vad: &mut VoiceActivityDetector,
    det: &mut Detector,
    tx: &Sender<String>,
) -> Result<()> {
    let mut cmd = Command::new("parec");
    cmd.args(["--raw", "--format=s16le", "--rate=16000", "--channels=1"]);
    if let Some(dev) = &opts.device {
        cmd.arg(format!("--device={dev}"));
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("lancement de parec : {e}"))?;
    let mut out = child.stdout.take().ok_or("sortie de parec indisponible")?;
    eprintln!(
        "[vad] capture démarrée ({})",
        opts.device.as_deref().unwrap_or("source par défaut")
    );

    let mut bytes = [0u8; CHUNK * 2];
    let mut frame = [0i16; CHUNK];
    let mut last_publish = Instant::now();
    let (mut peak, mut count) = (0.0f32, 0u32);
    let mut present_since: Option<Instant> = None;

    let result = loop {
        if let Err(e) = out.read_exact(&mut bytes) {
            break if e.kind() == io::ErrorKind::UnexpectedEof {
                Ok(())
            } else {
                Err(e.into())
            };
        }
        for (s, b) in frame.iter_mut().zip(bytes.chunks_exact(2)) {
            *s = i16::from_le_bytes([b[0], b[1]]);
        }
        let prob = vad.predict(frame);

        if let Some(present) = det.push(prob) {
            // Le cumul vaut toujours ≈ min_speech_s à la détection : il ne
            // mesure pas la durée réelle. La probabilité et la durée de
            // présence servent à calibrer `threshold` et `min_speech_s`.
            let (peak, mean) = det.window_stats();
            if present {
                present_since = Some(Instant::now());
                eprintln!(
                    "[vad] {} UTC parole détectée (cumul {:.1} s sur {} s ; proba max {peak:.2} ; proba moy. {mean:.2})",
                    utc_hms(),
                    det.speech_seconds(),
                    opts.window_s
                );
            } else {
                let duration = present_since.take().map_or(0, |t| t.elapsed().as_secs());
                eprintln!(
                    "[vad] {} UTC fin de parole (présence {duration} s ; cumul {:.1} s ; proba max {peak:.2})",
                    utc_hms(),
                    det.speech_seconds()
                );
            }
            publish(tx, det);
            last_publish = Instant::now();
        } else if last_publish.elapsed() >= HEARTBEAT {
            publish(tx, det);
            last_publish = Instant::now();
        }

        if opts.debug {
            peak = peak.max(prob);
            count += 1;
            if count == 31 {
                // environ une seconde
                eprintln!(
                    "[vad] proba max {peak:.2} ; parole cumulée {:.1} s",
                    det.speech_seconds()
                );
                peak = 0.0;
                count = 0;
            }
        }
    };

    let _ = child.kill();
    let _ = child.wait();
    result
}
