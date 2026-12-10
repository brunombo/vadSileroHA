//! Client HTTP minimal (bibliothèque standard seule) vers l'API REST de
//! Home Assistant, via le proxy du Supervisor (`http://supervisor/core/api`).

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Corps JSON de l'état publié pour le capteur binaire.
pub fn state_body(present: bool, speech_s: f32) -> String {
    let state = if present { "on" } else { "off" };
    format!(
        r#"{{"state":"{state}","attributes":{{"friendly_name":"Parole détectée","device_class":"sound","parole_cumulee_s":{speech_s:.1},"source":"vad_silero"}}}}"#
    )
}

/// Écrit l'état d'une entité (`POST /core/api/states/<entity_id>`).
/// Renvoie le code HTTP de la réponse.
pub fn post_state(host_port: &str, token: &str, entity_id: &str, body: &str) -> io::Result<u16> {
    let addr = host_port
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "adresse introuvable"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let host = host_port.split(':').next().unwrap_or(host_port);
    let request = format!(
        "POST /core/api/states/{entity_id} HTTP/1.1\r\n\
         Host: {host}\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes())?;

    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    let head = String::from_utf8_lossy(&response[..response.len().min(64)]);
    head.split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "réponse HTTP illisible"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn corps_json_attendu() {
        assert_eq!(
            state_body(true, 4.4),
            r#"{"state":"on","attributes":{"friendly_name":"Parole détectée","device_class":"sound","parole_cumulee_s":4.4,"source":"vad_silero"}}"#
        );
        assert!(state_body(false, 0.0).starts_with(r#"{"state":"off","#));
    }

    #[test]
    fn envoie_la_requete_et_lit_le_code() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let body = r#"{"state":"on"}"#;

        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            let mut buf = [0u8; 1024];
            while !String::from_utf8_lossy(&received).ends_with(r#"{"state":"on"}"#) {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0, "connexion fermée trop tôt");
                received.extend_from_slice(&buf[..n]);
            }
            s.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            String::from_utf8(received).unwrap()
        });

        let code = post_state(&addr, "jeton", "binary_sensor.parole_detectee", body).unwrap();
        let request = server.join().unwrap();

        assert_eq!(code, 201);
        assert!(
            request.starts_with("POST /core/api/states/binary_sensor.parole_detectee HTTP/1.1\r\n")
        );
        assert!(request.contains("\r\nHost: 127.0.0.1\r\n"));
        assert!(request.contains("\r\nAuthorization: Bearer jeton\r\n"));
        assert!(request.contains(&format!("\r\nContent-Length: {}\r\n", body.len())));
    }
}
