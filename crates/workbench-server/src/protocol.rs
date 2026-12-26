//! Lado servidor de `PersistentProtocol` (`ipc.net.ts`) como maquina de
//! estados pura, sin IO.

use crate::value::DecodeError;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Tamano fijo de cabecera: type(1) + id(4) + ack(4) + length(4).
pub const HEADER_LEN: usize = 13;
/// Tamano maximo del cuerpo de un frame: 256 MiB.
pub const MAX_FRAME_LEN: usize = 256 * 1024 * 1024;
/// Intervalo de KeepAlive de `ProtocolConstants.KeepAliveSendTime`.
pub const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(5);
/// Gracia de reconexion por defecto (`ProtocolConstants.ReconnectionGraceTime`: 3 h).
pub const RECONNECTION_GRACE_TIME: Duration = Duration::from_secs(3 * 60 * 60);
/// Gracia acortada cuando llega otra conexion (`ProtocolConstants.ReconnectionShortGraceTime`: 5 min).
pub const RECONNECTION_SHORT_GRACE_TIME: Duration = Duration::from_secs(5 * 60);
/// Espera minima entre dos ReplayRequest seguidos (`ipc.net.ts`).
const REPLAY_REQUEST_COOLDOWN: Duration = Duration::from_secs(10);

pub const PAUSE_FRAME: [u8; HEADER_LEN] = [FrameKind::Pause as u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
pub const RESUME_FRAME: [u8; HEADER_LEN] = [FrameKind::Resume as u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
pub const REPLAY_REQUEST_FRAME: [u8; HEADER_LEN] = [FrameKind::ReplayRequest as u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// `ProtocolMessageType` de `ipc.net.ts`, con los mismos valores numericos.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    None = 0,
    Regular = 1,
    Control = 2,
    Ack = 3,
    Disconnect = 5,
    ReplayRequest = 6,
    Pause = 7,
    Resume = 8,
    KeepAlive = 9,
}

impl FrameKind {
    fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(FrameKind::None),
            1 => Some(FrameKind::Regular),
            2 => Some(FrameKind::Control),
            3 => Some(FrameKind::Ack),
            5 => Some(FrameKind::Disconnect),
            6 => Some(FrameKind::ReplayRequest),
            7 => Some(FrameKind::Pause),
            8 => Some(FrameKind::Resume),
            9 => Some(FrameKind::KeepAlive),
            _ => None,
        }
    }
}

/// Mensajes que el protocolo entrega a la capa superior.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Regular(Vec<u8>),
    Control(Vec<u8>),
    Disconnect,
}

#[derive(Debug, Clone)]
struct Pending {
    id: u32,
    /// Frame ya codificado (conserva el `ack` con el que se envio).
    frame: Vec<u8>,
}

/// Estado del lado servidor de `PersistentProtocol`.
#[derive(Debug, Clone)]
pub struct Protocol {
    buffer: Vec<u8>,
    outgoing_msg_id: u32,
    outgoing_ack_id: u32,
    incoming_msg_id: u32,
    incoming_ack_id: u32,
    pending: VecDeque<Pending>,
    reconnecting: bool,
    paused: bool,
    replay_requested: bool,
    need_replay_request: bool,
    last_replay_request: Option<Instant>,
}

impl Default for Protocol {
    fn default() -> Self {
        Self::new()
    }
}

fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Quita lo ya leido. Un mensaje enorme no debe dejar reservada su memoria toda la sesion.
fn consume(buffer: &mut Vec<u8>, read: usize) {
    const KEEP: usize = 64 * 1024;
    buffer.drain(..read);
    if buffer.len() < KEEP {
        buffer.shrink_to(KEEP);
    }
}

fn encode_frame(kind: FrameKind, id: u32, ack: u32, data: &[u8]) -> Vec<u8> {
    let len = data.len() as u32;
    let mut out = Vec::with_capacity(HEADER_LEN + data.len());
    out.push(kind as u8);
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&ack.to_be_bytes());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(data);
    out
}

impl Protocol {
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            outgoing_msg_id: 0,
            outgoing_ack_id: 0,
            incoming_msg_id: 0,
            incoming_ack_id: 0,
            pending: VecDeque::new(),
            reconnecting: false,
            paused: false,
            replay_requested: false,
            need_replay_request: false,
            last_replay_request: None,
        }
    }

    /// Procesa un trozo del socket; devuelve error ante saltos de id (uso estricto).
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Incoming>, DecodeError> {
        self.push_inner(chunk, true)
    }

    /// Procesa un trozo segun `PersistentProtocol`: ante un salto pide replay en vez de cerrar.
    pub fn accept(&mut self, chunk: &[u8]) -> Result<Vec<Incoming>, DecodeError> {
        self.push_inner(chunk, false)
    }

    fn push_inner(&mut self, chunk: &[u8], strict_gaps: bool) -> Result<Vec<Incoming>, DecodeError> {
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.extend_from_slice(chunk);

        let mut out = Vec::new();
        let mut pos = 0usize;
        let result = self.drain_frames(&buffer, &mut pos, &mut out, strict_gaps);

        consume(&mut buffer, pos);
        self.buffer = buffer;
        result.map(|()| out)
    }

    fn drain_frames(
        &mut self,
        buffer: &[u8],
        pos: &mut usize,
        out: &mut Vec<Incoming>,
        strict_gaps: bool,
    ) -> Result<(), DecodeError> {
        while buffer.len() - *pos >= HEADER_LEN {
            let start = *pos;
            let kind_byte = buffer[start];
            let id = be_u32(&buffer[start + 1..start + 5]);
            let ack = be_u32(&buffer[start + 5..start + 9]);
            let len = be_u32(&buffer[start + 9..start + 13]) as usize;

            if len > MAX_FRAME_LEN {
                return Err(DecodeError("frame length exceeds 256 MiB"));
            }
            let total = HEADER_LEN + len;
            if buffer.len() - start < total {
                break;
            }

            let body = &buffer[start + HEADER_LEN..start + total];
            *pos = start + total;

            // El ack de cualquier frame se procesa antes de mirar el tipo.
            if ack > self.outgoing_ack_id {
                self.outgoing_ack_id = ack;
                while let Some(front) = self.pending.front() {
                    if front.id <= ack {
                        self.pending.pop_front();
                    } else {
                        break;
                    }
                }
            }

            let kind = FrameKind::from_u8(kind_byte)
                .ok_or(DecodeError("unknown protocol message type"))?;
            match kind {
                FrameKind::Regular => {
                    if id > self.incoming_msg_id {
                        if self.incoming_msg_id.checked_add(1) != Some(id) {
                            if strict_gaps {
                                return Err(DecodeError("gap in regular message ids"));
                            }
                            let now = Instant::now();
                            let ready = self
                                .last_replay_request
                                .is_none_or(|prev| now.duration_since(prev) > REPLAY_REQUEST_COOLDOWN);
                            if ready {
                                self.last_replay_request = Some(now);
                                self.need_replay_request = true;
                            }
                        } else {
                            self.incoming_msg_id = id;
                            out.push(Incoming::Regular(body.to_vec()));
                        }
                    }
                    // id duplicado o antiguo: se ignora.
                }
                FrameKind::Control => out.push(Incoming::Control(body.to_vec())),
                FrameKind::Disconnect => out.push(Incoming::Disconnect),
                FrameKind::ReplayRequest => {
                    self.replay_requested = true;
                }
                FrameKind::Pause => {
                    self.paused = true;
                }
                FrameKind::Resume => {
                    self.paused = false;
                }
                FrameKind::Ack | FrameKind::None | FrameKind::KeepAlive => {}
            }
        }
        Ok(())
    }

    /// Devuelve los bytes aun sin consumir (`readEntireBuffer` de `ipc.net.ts`).
    pub fn take_buffer(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buffer)
    }

    /// Inicia una reconexion limpiando el buffer del socket anterior y consumiendo `initial_chunk`.
    pub fn begin_accept_reconnection(&mut self, initial_chunk: &[u8]) -> Result<Vec<Incoming>, DecodeError> {
        self.reconnecting = true;
        self.buffer.clear();
        self.last_replay_request = None;
        self.replay_requested = false;
        self.need_replay_request = false;
        self.paused = false;
        if initial_chunk.is_empty() {
            Ok(Vec::new())
        } else {
            self.accept(initial_chunk)
        }
    }

    /// Termina la reconexion: envia Ack con lo recibido y reenvia todos los pendientes sin confirmar.
    pub fn end_accept_reconnection(&mut self) -> Vec<u8> {
        self.reconnecting = false;
        self.incoming_ack_id = self.incoming_msg_id;
        let mut out = encode_frame(FrameKind::Ack, 0, self.incoming_ack_id, &[]);
        out.extend_from_slice(&self.replay());
        out
    }

    pub fn is_reconnecting(&self) -> bool {
        self.reconnecting
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Devuelve un frame `ReplayRequest` si se detecto un salto de ids.
    pub fn take_replay_request(&mut self) -> Option<Vec<u8>> {
        if !self.need_replay_request {
            return None;
        }
        self.need_replay_request = false;
        Some(REPLAY_REQUEST_FRAME.to_vec())
    }

    /// Devuelve los pendientes si el par envio `ReplayRequest`.
    pub fn take_replay(&mut self) -> Option<Vec<u8>> {
        if !self.replay_requested {
            return None;
        }
        self.replay_requested = false;
        let bytes = self.replay();
        (!bytes.is_empty()).then_some(bytes)
    }

    /// Frame `Disconnect` para cierre ordenado.
    pub fn send_disconnect(&self) -> Vec<u8> {
        encode_frame(FrameKind::Disconnect, 0, 0, &[])
    }

    /// Guarda un mensaje regular hasta que lo confirmen y lo devuelve para enviarlo; el frame lleva el ack de lo recibido hasta ahora.
    pub fn queue_regular(&mut self, data: &[u8]) -> &[u8] {
        self.outgoing_msg_id = self.outgoing_msg_id.wrapping_add(1);
        let id = self.outgoing_msg_id;
        self.incoming_ack_id = self.incoming_msg_id;
        let frame = encode_frame(FrameKind::Regular, id, self.incoming_ack_id, data);
        self.pending.push_back(Pending { id, frame });
        self.pending.back().map(|pending| pending.frame.as_slice()).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn send_regular(&mut self, data: &[u8]) -> Vec<u8> {
        self.queue_regular(data).to_vec()
    }

    /// Envia un mensaje de control (no cuenta para ids ni acks).
    pub fn send_control(&mut self, data: &[u8]) -> Vec<u8> {
        encode_frame(FrameKind::Control, 0, 0, data)
    }

    /// Devuelve un frame Ack si hay mensajes regulares recibidos sin confirmar.
    pub fn take_ack(&mut self) -> Option<Vec<u8>> {
        if self.incoming_msg_id <= self.incoming_ack_id {
            return None;
        }
        self.incoming_ack_id = self.incoming_msg_id;
        Some(encode_frame(FrameKind::Ack, 0, self.incoming_ack_id, &[]))
    }

    /// KeepAlive: confirma implicitamente todo lo recibido hasta el momento.
    pub fn keep_alive(&mut self) -> Vec<u8> {
        self.incoming_ack_id = self.incoming_msg_id;
        encode_frame(FrameKind::KeepAlive, 0, self.incoming_ack_id, &[])
    }

    /// Re-codifica todos los mensajes regulares enviados y aun no confirmados.
    pub fn replay(&mut self) -> Vec<u8> {
        let total: usize = self.pending.iter().map(|p| p.frame.len()).sum();
        let mut out = Vec::with_capacity(total);
        for pending in &self.pending {
            out.extend_from_slice(&pending.frame);
        }
        out
    }
}

/// Frame completo de `PersistentProtocol` sin interpretar su contenido, para el relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFrame {
    pub kind: FrameKind,
    pub bytes: Vec<u8>,
}

/// Ensambla frames enteros del flujo de bytes para no partirlos al cambiar de socket.
#[derive(Debug, Default)]
pub struct FrameAssembler {
    buffer: Vec<u8>,
}

impl FrameAssembler {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<RawFrame>, DecodeError> {
        self.buffer.extend_from_slice(chunk);
        let mut frames = Vec::new();
        let mut pos = 0usize;
        while self.buffer.len() - pos >= HEADER_LEN {
            let kind = FrameKind::from_u8(self.buffer[pos])
                .ok_or(DecodeError("unknown protocol message type"))?;
            let len = be_u32(&self.buffer[pos + 9..pos + 13]) as usize;
            if len > MAX_FRAME_LEN {
                return Err(DecodeError("frame length exceeds 256 MiB"));
            }
            let total = HEADER_LEN + len;
            if self.buffer.len() - pos < total {
                break;
            }
            frames.push(RawFrame {
                kind,
                bytes: self.buffer[pos..pos + total].to_vec(),
            });
            pos += total;
        }
        consume(&mut self.buffer, pos);
        Ok(frames)
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_mensaje_enorme_no_deja_reservada_su_memoria() {
        let big = regular(1, 0, &vec![7; 8 * 1024 * 1024]);
        let (mut protocol, mut assembler) = (Protocol::new(), FrameAssembler::default());
        for chunk in big.chunks(256 * 1024) {
            protocol.push(chunk).unwrap();
            assembler.push(chunk).unwrap();
        }
        assert!(protocol.buffer.capacity() < 1024 * 1024 && assembler.buffer.capacity() < 1024 * 1024);
    }

    fn raw_frame(kind: u8, id: u32, ack: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(kind);
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(&ack.to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
        out
    }

    fn regular(id: u32, ack: u32, data: &[u8]) -> Vec<u8> {
        raw_frame(FrameKind::Regular as u8, id, ack, data)
    }

    fn ack_frame(ack: u32) -> Vec<u8> {
        raw_frame(FrameKind::Ack as u8, 0, ack, &[])
    }

    #[test]
    fn frame_kind_values_match_typescript() {
        assert_eq!(FrameKind::None as u8, 0);
        assert_eq!(FrameKind::Regular as u8, 1);
        assert_eq!(FrameKind::Control as u8, 2);
        assert_eq!(FrameKind::Ack as u8, 3);
        assert_eq!(FrameKind::Disconnect as u8, 5);
        assert_eq!(FrameKind::ReplayRequest as u8, 6);
        assert_eq!(FrameKind::Pause as u8, 7);
        assert_eq!(FrameKind::Resume as u8, 8);
        assert_eq!(FrameKind::KeepAlive as u8, 9);
    }

    #[test]
    fn golden_outgoing_frames() {
        let mut protocol = Protocol::new();
        assert_eq!(
            protocol.send_regular(b"hi"),
            vec![
                0x01, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2, b'h', b'i'
            ]
        );
        assert_eq!(
            protocol.send_control(b"c"),
            vec![0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, b'c']
        );
        assert_eq!(
            protocol.keep_alive(),
            vec![0x09, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(protocol.take_ack(), None);
    }

    #[test]
    fn golden_incoming_and_acks() {
        let mut protocol = Protocol::new();
        let got = protocol
            .push(&[0x01, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2, b'o', b'k'])
            .unwrap();
        assert_eq!(got, vec![Incoming::Regular(b"ok".to_vec())]);
        assert_eq!(
            protocol.take_ack(),
            Some(vec![0x03, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0])
        );
        assert_eq!(protocol.take_ack(), None);

        // Un regular enviado tambien lleva el ack.
        assert_eq!(
            protocol.send_regular(b"z"),
            vec![0x01, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, b'z']
        );
        assert_eq!(protocol.take_ack(), None);
    }

    #[test]
    fn golden_ack_keepalive_and_control() {
        let mut protocol = Protocol::new();
        let data = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, b'x'];
        assert_eq!(
            protocol.push(&data).unwrap(),
            vec![Incoming::Control(vec![b'x'])]
        );
        assert_eq!(
            protocol.keep_alive(),
            vec![0x09, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn regular_ids_start_at_one_and_duplicates_are_ignored() {
        let mut protocol = Protocol::new();

        // id 0 y ids antiguos se ignoran.
        assert_eq!(protocol.push(&regular(0, 0, b"zero")).unwrap(), vec![]);
        // Un salto (primer id = 2) es error.
        assert!(protocol.push(&regular(2, 0, b"gap")).is_err());

        let mut protocol = Protocol::new();
        assert_eq!(
            protocol.push(&regular(1, 0, b"one")).unwrap(),
            vec![Incoming::Regular(b"one".to_vec())]
        );
        // Duplicado: se ignora sin error.
        assert_eq!(protocol.push(&regular(1, 0, b"dup")).unwrap(), vec![]);
        assert_eq!(
            protocol.push(&regular(2, 0, b"two")).unwrap(),
            vec![Incoming::Regular(b"two".to_vec())]
        );
        // id 1 de nuevo sigue siendo duplicado.
        assert_eq!(protocol.push(&regular(1, 0, b"old")).unwrap(), vec![]);
        // Salto 2 -> 4 es error.
        assert!(protocol.push(&regular(4, 0, b"four")).is_err());
    }

    #[test]
    fn pending_messages_are_dropped_when_acked() {
        let mut protocol = Protocol::new();
        let first = protocol.send_regular(b"first");
        let second = protocol.send_regular(b"second");
        let third = protocol.send_regular(b"third");

        assert_eq!(protocol.replay(), [first.clone(), second.clone(), third.clone()].concat());

        // Ack de 1: se descarta solo el primero.
        assert_eq!(protocol.push(&ack_frame(1)).unwrap(), vec![]);
        assert_eq!(protocol.replay(), [second.clone(), third.clone()].concat());

        // Ack dentro de un Control/KeepAlive tambien cuenta.
        let control_with_ack = raw_frame(FrameKind::Control as u8, 0, 2, b"c");
        assert_eq!(
            protocol.push(&control_with_ack).unwrap(),
            vec![Incoming::Control(b"c".to_vec())]
        );
        assert_eq!(protocol.replay(), third.clone());

        // Acks antiguos no resucitan nada.
        protocol.push(&ack_frame(1)).unwrap();
        assert_eq!(protocol.replay(), third.clone());

        // Ack de 3 descarta el ultimo.
        protocol.push(&ack_frame(3)).unwrap();
        assert_eq!(protocol.replay(), Vec::<u8>::new());

        // Un ack mayor que todos los enviados tambien los descarta.
        let mut protocol = Protocol::new();
        let _ = protocol.send_regular(b"a");
        protocol.push(&ack_frame(99)).unwrap();
        assert_eq!(protocol.replay(), Vec::<u8>::new());
    }

    #[test]
    fn replay_preserves_original_bytes() {
        let mut protocol = Protocol::new();
        let f1 = protocol.send_regular(b"abc");
        protocol.push(&regular(1, 0, b"in")).unwrap();
        let f2 = protocol.send_regular(b"def");
        // f2 lleva ack=1; f1 ack=0.
        assert_ne!(f1, f2);
        protocol.push(&ack_frame(1)).unwrap();
        assert_eq!(protocol.replay(), f2);

        // Ningun ack recibido: se reenvian tal cual.
        let mut protocol = Protocol::new();
        let a = protocol.send_regular(b"a");
        let b = protocol.send_regular(b"b");
        protocol.push(&regular(1, 0, b"x")).unwrap();
        let c = protocol.send_regular(b"c");
        assert_eq!(protocol.replay(), [a, b, c.clone()].concat());
        let _ = c;
    }

    #[test]
    fn control_keepalive_replay_pause_resume_parse_without_error() {
        let mut protocol = Protocol::new();
        let pause = raw_frame(FrameKind::Pause as u8, 0, 0, &[]);
        let resume = raw_frame(FrameKind::Resume as u8, 0, 0, &[]);
        let keep_alive = raw_frame(FrameKind::KeepAlive as u8, 0, 0, &[]);
        let replay_req = raw_frame(FrameKind::ReplayRequest as u8, 0, 0, &[]);
        let none = raw_frame(FrameKind::None as u8, 0, 0, b"ignored");
        let mut stream = Vec::new();
        stream.extend_from_slice(&pause);
        stream.extend_from_slice(&resume);
        stream.extend_from_slice(&keep_alive);
        stream.extend_from_slice(&replay_req);
        stream.extend_from_slice(&none);
        assert_eq!(protocol.push(&stream).unwrap(), vec![]);

        // ReplayRequest puede traer ack y descarta pendientes.
        let _ = protocol.send_regular(b"one");
        let two = protocol.send_regular(b"two");
        let replay_req_ack = raw_frame(FrameKind::ReplayRequest as u8, 0, 1, &[]);
        assert_eq!(protocol.push(&replay_req_ack).unwrap(), vec![]);
        assert_eq!(protocol.replay(), two);

        // KeepAlive con ack=2 limpia el resto.
        let keep_alive_ack = raw_frame(FrameKind::KeepAlive as u8, 0, 2, &[]);
        assert_eq!(protocol.push(&keep_alive_ack).unwrap(), vec![]);
        assert_eq!(protocol.replay(), Vec::<u8>::new());
    }

    #[test]
    fn disconnect_is_delivered() {
        let mut protocol = Protocol::new();
        let disc = raw_frame(FrameKind::Disconnect as u8, 0, 0, &[]);
        assert_eq!(protocol.push(&disc).unwrap(), vec![Incoming::Disconnect]);

        // Con cuerpo no vacio tambien, y se sigue parseando lo siguiente.
        let mut protocol = Protocol::new();
        let mut stream = raw_frame(FrameKind::Disconnect as u8, 0, 0, b"bye");
        stream.extend_from_slice(&regular(1, 0, b"after"));
        assert_eq!(
            protocol.push(&stream).unwrap(),
            vec![Incoming::Disconnect, Incoming::Regular(b"after".to_vec())]
        );
    }

    #[test]
    fn partial_chunks_and_byte_by_byte() {
        let data1: Vec<u8> = (0..300u32).map(|i| (i % 251) as u8).collect();
        let data2 = vec![0xAA, 0xBB, 0xCC, 0xDD];
        let ctrl = b"control-payload".to_vec();

        let mut stream = Vec::new();
        stream.extend_from_slice(&regular(1, 0, &data1));
        stream.extend_from_slice(&raw_frame(FrameKind::Control as u8, 0, 0, &ctrl));
        stream.extend_from_slice(&regular(2, 0, &data2));
        stream.extend_from_slice(&raw_frame(FrameKind::Pause as u8, 0, 0, &[]));
        stream.extend_from_slice(&regular(2, 0, b"duplicate-ignored"));
        stream.extend_from_slice(&regular(3, 0, b"last"));
        stream.extend_from_slice(&raw_frame(FrameKind::Disconnect as u8, 0, 0, &[]));

        let expected = vec![
            Incoming::Regular(data1.clone()),
            Incoming::Control(ctrl.clone()),
            Incoming::Regular(data2.clone()),
            Incoming::Regular(b"last".to_vec()),
            Incoming::Disconnect,
        ];

        // Todo en un solo chunk.
        let mut protocol = Protocol::new();
        assert_eq!(protocol.push(&stream).unwrap(), expected);

        // Byte a byte.
        let mut protocol = Protocol::new();
        let mut got = Vec::new();
        for byte in &stream {
            got.extend(protocol.push(std::slice::from_ref(byte)).unwrap());
        }
        assert_eq!(got, expected);

        // Distintos tamanos de trozo y prefijos de 0 bytes.
        for chunk_size in [2usize, 3, 7, 12, 13, 14, 31, 64, 511] {
            let mut protocol = Protocol::new();
            let mut got = Vec::new();
            for chunk in stream.chunks(chunk_size) {
                got.extend(protocol.push(chunk).unwrap());
            }
            got.extend(protocol.push(&[]).unwrap());
            assert_eq!(got, expected, "chunk size {chunk_size}");
        }
    }

    #[test]
    fn oversized_frames_are_rejected_immediately() {
        let mut protocol = Protocol::new();
        let too_big = (MAX_FRAME_LEN as u32) + 1;
        let frame = raw_frame(FrameKind::Regular as u8, 1, 0, &[]);
        let mut header = frame[..HEADER_LEN].to_vec();
        header[9..13].copy_from_slice(&too_big.to_be_bytes());
        assert!(protocol.push(&header).is_err());

        // Cualquier tipo de frame con longitud excesiva.
        let mut protocol = Protocol::new();
        let mut header = raw_frame(FrameKind::Control as u8, 0, 0, &[]);
        header[9..13].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(protocol.push(&header).is_err());

        // Justo 256 MiB no se rechaza por longitud; solo espera el cuerpo.
        let mut protocol = Protocol::new();
        let mut header = raw_frame(FrameKind::Regular as u8, 1, 0, &[]);
        header[9..13].copy_from_slice(&(MAX_FRAME_LEN as u32).to_be_bytes());
        assert_eq!(protocol.push(&header).unwrap(), vec![]);
    }

    #[test]
    fn unknown_frame_type_is_error() {
        let mut protocol = Protocol::new();
        let frame = raw_frame(4, 0, 0, &[]);
        assert!(protocol.push(&frame).is_err());
    }

    #[test]
    fn truncation_never_errors_early_or_panics() {
        let frame = regular(1, 0, b"truncate-me");
        for cut in 0..frame.len() {
            let mut protocol = Protocol::new();
            let got = protocol.push(&frame[..cut]).unwrap();
            assert!(got.is_empty(), "cut {cut}");
        }
        // Y al completarlo funciona.
        let mut protocol = Protocol::new();
        assert_eq!(protocol.push(&frame[..HEADER_LEN]).unwrap(), vec![]);
        let got = protocol.push(&frame[HEADER_LEN..]).unwrap();
        assert_eq!(got, vec![Incoming::Regular(b"truncate-me".to_vec())]);
    }
}
