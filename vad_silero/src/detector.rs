//! Décision « des gens parlent » à partir des probabilités Silero.
//!
//! Deux étages :
//! 1. Hystérésis par trame, inspirée de `VADIterator` (silero-vad) : entrée en
//!    parole au-dessus de `threshold`, sortie après `min_silence_ms` de silence
//!    amorcé par une trame sous `threshold - 0.15`.
//! 2. Cumul de parole sur une fenêtre glissante : la présence passe à vrai quand
//!    la parole cumulée atteint `min_speech_s` sur les `window_s` dernières
//!    secondes, et repasse à faux quand ce cumul redescend sous le seuil.

use std::collections::VecDeque;

/// Durée d'une trame Silero : 512 échantillons à 16 kHz.
pub const FRAME_MS: u32 = 32;

pub struct Config {
    pub threshold: f32,
    pub min_silence_ms: u32,
    pub window_s: f32,
    pub min_speech_s: f32,
}

pub struct Detector {
    threshold: f32,
    neg_threshold: f32,
    min_silence_frames: u32,
    min_speech_frames: usize,
    window_len: usize,
    window: VecDeque<bool>,
    /// Probabilités Silero des trames de la fenêtre (pour le diagnostic).
    probs: VecDeque<f32>,
    speech_in_window: usize,
    triggered: bool,
    silence_frames: Option<u32>,
    present: bool,
}

impl Detector {
    pub fn new(c: &Config) -> Self {
        let frame_s = FRAME_MS as f32 / 1000.0;
        let window_len = (c.window_s / frame_s).round().max(1.0) as usize;
        Detector {
            threshold: c.threshold,
            neg_threshold: (c.threshold - 0.15).max(0.01),
            min_silence_frames: c.min_silence_ms.div_ceil(FRAME_MS).max(1),
            min_speech_frames: (c.min_speech_s / frame_s).ceil().max(1.0) as usize,
            window_len,
            window: VecDeque::with_capacity(window_len + 1),
            probs: VecDeque::with_capacity(window_len + 1),
            speech_in_window: 0,
            triggered: false,
            silence_frames: None,
            present: false,
        }
    }

    /// Traite la probabilité d'une trame. Renvoie `Some(état)` quand la
    /// présence de parole change, `None` sinon.
    pub fn push(&mut self, prob: f32) -> Option<bool> {
        if prob >= self.threshold {
            self.triggered = true;
            self.silence_frames = None;
        } else if self.triggered {
            match self.silence_frames.as_mut() {
                Some(n) => *n += 1,
                None if prob < self.neg_threshold => self.silence_frames = Some(1),
                None => {}
            }
            if self
                .silence_frames
                .is_some_and(|n| n >= self.min_silence_frames)
            {
                self.triggered = false;
                self.silence_frames = None;
            }
        }

        self.window.push_back(self.triggered);
        self.probs.push_back(prob);
        if self.triggered {
            self.speech_in_window += 1;
        }
        if self.window.len() > self.window_len {
            self.probs.pop_front();
            if self.window.pop_front() == Some(true) {
                self.speech_in_window -= 1;
            }
        }

        let present = self.speech_in_window >= self.min_speech_frames;
        if present != self.present {
            self.present = present;
            Some(present)
        } else {
            None
        }
    }

    pub fn present(&self) -> bool {
        self.present
    }

    /// Parole cumulée dans la fenêtre, en secondes.
    pub fn speech_seconds(&self) -> f32 {
        self.speech_in_window as f32 * FRAME_MS as f32 / 1000.0
    }

    /// Probabilité maximale et probabilité moyenne des trames au-dessus du
    /// seuil, sur la fenêtre. Sert à calibrer `threshold` après un faux positif.
    pub fn window_stats(&self) -> (f32, f32) {
        let peak = self.probs.iter().copied().fold(0.0, f32::max);
        let (sum, n) = self
            .probs
            .iter()
            .filter(|&&p| p >= self.threshold)
            .fold((0.0, 0u32), |(s, n), &p| (s + p, n + 1));
        (peak, if n > 0 { sum / n as f32 } else { 0.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config {
            threshold: 0.5,
            min_silence_ms: 300,
            window_s: 30.0,
            min_speech_s: 4.0,
        }
    }

    /// Nombre de trames pour une durée en secondes.
    fn frames(s: f32) -> usize {
        (s * 1000.0 / FRAME_MS as f32).round() as usize
    }

    #[test]
    fn silence_ne_declenche_jamais() {
        let mut d = Detector::new(&cfg());
        for _ in 0..frames(120.0) {
            assert_eq!(d.push(0.02), None);
        }
        assert!(!d.present());
    }

    #[test]
    fn parole_continue_declenche_apres_min_speech() {
        let mut d = Detector::new(&cfg());
        let mut on_at = None;
        for i in 0..frames(10.0) {
            if d.push(0.9) == Some(true) {
                on_at = Some(i + 1);
                break;
            }
        }
        // ceil(4000 / 32) = 125 trames
        assert_eq!(on_at, Some(125));
    }

    #[test]
    fn rafales_breves_restent_sous_le_seuil() {
        // 1 s de parole toutes les 10 s : environ 3 s cumulées sur 30 s.
        let mut d = Detector::new(&cfg());
        for _ in 0..12 {
            for _ in 0..frames(1.0) {
                d.push(0.9);
            }
            for _ in 0..frames(9.0) {
                d.push(0.02);
            }
            assert!(!d.present(), "cumul = {}", d.speech_seconds());
        }
    }

    #[test]
    fn retombe_quand_la_parole_sort_de_la_fenetre() {
        let mut d = Detector::new(&cfg());
        for _ in 0..frames(5.0) {
            d.push(0.9);
        }
        assert!(d.present());
        let mut off_after = None;
        for i in 0..frames(40.0) {
            if d.push(0.02) == Some(false) {
                off_after = Some(i + 1);
                break;
            }
        }
        let off = off_after.expect("doit repasser à faux");
        let s = off as f32 * FRAME_MS as f32 / 1000.0;
        assert!((24.0..=31.0).contains(&s), "retombée après {s} s");
    }

    #[test]
    fn hysteresis_zone_intermediaire_maintient_la_parole() {
        let mut d = Detector::new(&cfg());
        d.push(0.9);
        // 0,4 est entre le seuil de sortie (0,35) et le seuil d'entrée (0,5).
        for _ in 0..frames(5.0) {
            d.push(0.4);
        }
        assert!(d.present());
    }

    #[test]
    fn stats_de_fenetre_max_et_moyenne_au_dessus_du_seuil() {
        let mut d = Detector::new(&cfg());
        d.push(0.9);
        d.push(0.7);
        d.push(0.1);
        let (peak, mean) = d.window_stats();
        assert!((peak - 0.9).abs() < 1e-6);
        // moyenne des seules trames >= 0,5 : (0,9 + 0,7) / 2
        assert!((mean - 0.8).abs() < 1e-6);
    }

    #[test]
    fn stats_oublient_les_trames_sorties_de_la_fenetre() {
        let mut d = Detector::new(&cfg());
        d.push(0.99);
        for _ in 0..frames(31.0) {
            d.push(0.02);
        }
        let (peak, mean) = d.window_stats();
        assert!(peak < 0.5, "peak = {peak}");
        assert_eq!(mean, 0.0);
    }

    #[test]
    fn silence_court_ne_coupe_pas_la_parole() {
        let mut d = Detector::new(&cfg());
        d.push(0.9);
        // 256 ms de silence < 300 ms : la parole continue.
        for _ in 0..8 {
            d.push(0.1);
        }
        let before = d.speech_seconds();
        d.push(0.9);
        assert!((d.speech_seconds() - before - 0.032).abs() < 1e-4);
        assert!((before - 9.0 * 0.032).abs() < 1e-4);
    }
}
