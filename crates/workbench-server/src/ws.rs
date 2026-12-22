//! WebSocket minimo del lado servidor (RFC 6455): mensajes binarios, sin extensiones.

use base64::Engine;
use sha1::{Digest, Sha1};
use std::io::{self, Read};

const MAX_MESSAGE: u64 = 256 * 1024 * 1024;
/// Tamano maximo de cada frame binario enviado al navegador (como `WebSocketNodeSocket`).
pub const MAX_CHUNK: usize = 256 * 1024;

pub fn accept_key(key: &str) -> String {
    let mut sha = Sha1::new();
    sha.update(key.trim().as_bytes());
    sha.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    base64::engine::general_purpose::STANDARD.encode(sha.finalize())
}

/// Encabeza `payload` como un unico mensaje; el servidor no enmascara.
pub fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(0x80 | opcode);
    match payload.len() {
        len if len < 126 => out.push(len as u8),
        len if len <= 0xffff => {
            out.push(126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            out.push(127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    out
}

/// Parte envios grandes en frames binarios de 256 KiB para no bloquear KeepAlive ni Ping.
pub fn binary_frames(payload: &[u8]) -> Vec<Vec<u8>> {
    if payload.len() <= MAX_CHUNK {
        return vec![frame(2, payload)];
    }
    payload.chunks(MAX_CHUNK).map(|chunk| frame(2, chunk)).collect()
}

pub enum Message {
    Data(Vec<u8>),
    Ping(Vec<u8>),
    Close,
}

/// Lee un frame. Los fragmentos se entregan sueltos: el protocolo de VS Code es un
/// flujo de bytes, asi que no importa donde corta cada mensaje.
pub fn read(input: &mut impl Read) -> io::Result<Message> {
    loop {
        let mut head = [0u8; 2];
        input.read_exact(&mut head)?;
        let opcode = head[0] & 0x0f;
        let bad = |text: &str| io::Error::new(io::ErrorKind::InvalidData, text.to_owned());
        if head[0] & 0x70 != 0 {
            return Err(bad("extension de WebSocket no negociada"));
        }
        if head[1] & 0x80 == 0 {
            return Err(bad("frame de cliente sin enmascarar"));
        }
        let len = match head[1] & 0x7f {
            126 => {
                let mut b = [0u8; 2];
                input.read_exact(&mut b)?;
                u16::from_be_bytes(b) as u64
            }
            127 => {
                let mut b = [0u8; 8];
                input.read_exact(&mut b)?;
                u64::from_be_bytes(b)
            }
            len => len as u64,
        };
        if len > MAX_MESSAGE || (opcode >= 8 && len > 125) {
            return Err(bad("frame demasiado grande"));
        }
        let mut mask = [0u8; 4];
        input.read_exact(&mut mask)?;
        // `take` hace crecer el buffer con lo que llega, no con lo que el cliente declara.
        let mut data = Vec::new();
        input.by_ref().take(len).read_to_end(&mut data)?;
        if data.len() as u64 != len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        for (i, byte) in data.iter_mut().enumerate() {
            *byte ^= mask[i & 3];
        }
        return Ok(match opcode {
            0..=2 => Message::Data(data),
            8 => Message::Close,
            9 => Message::Ping(data),
            10 => continue,
            _ => return Err(bad("opcode desconocido")),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clave_del_rfc() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn desenmascara_y_rechaza_sin_mascara() {
        let raw = [0x82, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58];
        assert!(matches!(read(&mut &raw[..]).unwrap(), Message::Data(d) if d == b"Hello"));
        assert!(read(&mut &[0x82, 0x01, 0x00][..]).is_err());
        assert!(read(&mut &raw[..8]).is_err());
    }

    #[test]
    fn longitudes() {
        assert_eq!(frame(2, &[0; 125]).len(), 127);
        assert_eq!(frame(2, &[0; 126]).len(), 130);
        assert_eq!(frame(2, &[0; 65536]).len(), 65546);
    }
}
