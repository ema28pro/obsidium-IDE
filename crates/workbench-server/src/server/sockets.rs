//! Conexiones WebSocket: saludo, canales y motor de extensiones.

use super::*;

pub(super) fn random_reconnection_token() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn reject_ws(writer: &WsWriter, handshake: &mut Protocol, token: &str, reason: &str) {
    eprintln!("[workbench] conexion rechazada ({}): {reason}", short_token(token));
    let err = json!({ "type": "error", "reason": reason });
    let _ = writer.send_binary(&handshake.send_control(err.to_string().as_bytes()));
    writer.close();
}

impl Shared {
    /// Saludo de `remoteAgentConnection.ts`: auth -> sign -> connectionType -> ok / relay.
    pub(super) fn handle_ws(
        self: Arc<Self>,
        mut reader: BufReader<TcpStream>,
        stream: TcpStream,
        reconnection: bool,
        reconnection_token: String,
    ) -> io::Result<()> {
        let writer = Arc::new(WsWriter::new(stream));
        let mut handshake = Protocol::new();
        let Some((desired_type, initial_chunk)) =
            self.run_handshake(&mut reader, &writer, &mut handshake, &reconnection_token)?
        else {
            writer.close();
            return Ok(());
        };

        // Llego una conexion valida: acorta el plazo de sesiones desconectadas antiguas.
        self.shorten_grace_times(self.timings.short_grace_time);

        match desired_type {
            Some(1) => self.handle_management(&mut reader, writer, &mut handshake, reconnection, reconnection_token, initial_chunk),
            #[cfg(windows)]
            Some(2) => self.handle_exthost(&mut reader, writer, &mut handshake, reconnection, reconnection_token, initial_chunk),
            _ => {
                reject_ws(&writer, &mut handshake, &reconnection_token, "Tipo de conexion no disponible todavia");
                Ok(())
            }
        }
    }

    fn run_handshake(
        &self,
        reader: &mut BufReader<TcpStream>,
        writer: &Arc<WsWriter>,
        handshake: &mut Protocol,
        token: &str,
    ) -> io::Result<Option<(Option<i64>, Vec<u8>)>> {
        let mut waiting_type = false;
        let short = short_token(token);
        loop {
            let data = match ws::read(reader) {
                Ok(ws::Message::Data(data)) => data,
                Ok(ws::Message::Ping(data)) => {
                    let _ = writer.send_raw(ws::frame(10, &data));
                    continue;
                }
                Ok(ws::Message::Close) => {
                    eprintln!("[workbench] handshake ({short}): cliente cerro WebSocket");
                    let _ = writer.send_raw(ws::frame(8, &[]));
                    return Ok(None);
                }
                Err(error) => {
                    eprintln!("[workbench] handshake ({short}): error leyendo WebSocket: {error}");
                    return Err(error);
                }
            };
            let messages = match handshake.accept(&data) {
                Ok(messages) => messages,
                Err(error) => {
                    eprintln!("[workbench] handshake ({short}): error de protocolo: {error}");
                    return Err(io::Error::new(io::ErrorKind::InvalidData, error.to_string()));
                }
            };
            for message in messages {
                match (waiting_type, message) {
                    (_, Incoming::Disconnect) => {
                        eprintln!("[workbench] handshake ({short}): Disconnect recibido");
                        return Ok(None);
                    }
                    (false, Incoming::Control(raw)) => {
                        let msg: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_default();
                        if msg["type"] != "auth" || !msg["auth"].as_str().is_some_and(|t| same_secret(t, &self.token)) {
                            reject_ws(writer, handshake, token, "Unauthorized client refused");
                            return Ok(None);
                        }
                        let sign = json!({ "type": "sign", "data": "obsidium", "signedData": "obsidium" });
                        let _ = writer.send_binary(&handshake.send_control(sign.to_string().as_bytes()));
                        waiting_type = true;
                    }
                    (true, Incoming::Control(raw)) => {
                        let msg: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_default();
                        if msg["type"] != "connectionType" {
                            reject_ws(writer, handshake, token, "Invalid second message");
                            return Ok(None);
                        }
                        let desired = msg["desiredConnectionType"].as_i64();
                        return Ok(Some((desired, handshake.take_buffer())));
                    }
                    _ => {}
                }
            }
        }
    }

    fn handle_management(
        &self,
        reader: &mut BufReader<TcpStream>,
        writer: Arc<WsWriter>,
        handshake: &mut Protocol,
        reconnection: bool,
        reconnection_token: String,
        initial_chunk: Vec<u8>,
    ) -> io::Result<()> {
        let short = short_token(&reconnection_token);
        let (session, generation, mut awaiting_context, initial_messages) = if reconnection {
            let (existing, seen_before) = {
                let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                (
                    sessions.management.get(&reconnection_token).cloned(),
                    sessions.all_tokens.contains(&reconnection_token),
                )
            };
            let Some(session) = existing else {
                let reason = if seen_before {
                    "Unknown reconnection token (seen before)"
                } else {
                    "Unknown reconnection token (never seen)"
                };
                reject_ws(&writer, handshake, &reconnection_token, reason);
                return Ok(());
            };
            let _ = writer.send_binary(&handshake.send_control(br#"{"type":"ok"}"#));
            let Some((generation, initial_messages)) = session.accept_reconnection(writer.clone(), &initial_chunk) else {
                reject_ws(&writer, handshake, &reconnection_token, "Unknown reconnection token (seen before)");
                return Ok(());
            };
            eprintln!("[workbench] management ({short}): cliente reconectado");
            (session, generation, false, initial_messages)
        } else {
            let session = {
                let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                if sessions.management.contains_key(&reconnection_token) {
                    drop(sessions);
                    reject_ws(&writer, handshake, &reconnection_token, "Duplicate reconnection token");
                    return Ok(());
                }
                let _ = writer.send_binary(&handshake.send_control(br#"{"type":"ok"}"#));
                let session = Arc::new(ManagementSession::new(reconnection_token.clone(), writer.clone()));
                sessions.management.insert(reconnection_token.clone(), session.clone());
                sessions.all_tokens.insert(reconnection_token.clone());
                session
            };
            let initial_messages = if initial_chunk.is_empty() {
                Vec::new()
            } else {
                match session.ipc.link.receive(&initial_chunk) {
                    Ok(msgs) => msgs,
                    Err(error) => {
                        eprintln!("[workbench] management ({short}): error en datos iniciales: {error}");
                        session.on_socket_dropped(&writer, 1, self.timings.grace_time);
                        return Ok(());
                    }
                }
            };
            (session, 1, true, initial_messages)
        };

        if self.dispatch_management(&session, &mut awaiting_context, initial_messages) {
            return Ok(());
        }

        loop {
            let data = match ws::read(reader) {
                Ok(ws::Message::Data(data)) => data,
                Ok(ws::Message::Ping(data)) => {
                    let _ = writer.send_raw(ws::frame(10, &data));
                    continue;
                }
                Ok(ws::Message::Close) => {
                    eprintln!("[workbench] management ({short}): cliente cerro WebSocket");
                    let _ = writer.send_raw(ws::frame(8, &[]));
                    break;
                }
                Err(error) => {
                    eprintln!("[workbench] management ({short}): error leyendo WebSocket: {error}");
                    break;
                }
            };
            let messages = match session.ipc.link.receive(&data) {
                Ok(messages) => messages,
                Err(error) => {
                    eprintln!("[workbench] management ({short}): error de protocolo: {error}");
                    break;
                }
            };
            if self.dispatch_management(&session, &mut awaiting_context, messages) {
                return Ok(());
            }
        }

        session.on_socket_dropped(&writer, generation, self.timings.grace_time);
        Ok(())
    }

    /// Procesa mensajes de management; devuelve `true` si llego `Disconnect`.
    fn dispatch_management(
        &self,
        session: &Arc<ManagementSession>,
        awaiting_context: &mut bool,
        messages: Vec<Incoming>,
    ) -> bool {
        for message in messages {
            match message {
                Incoming::Disconnect => {
                    eprintln!("[workbench] management ({}): Disconnect recibido", short_token(&session.token));
                    self.dispose_management(&session.token, false);
                    return true;
                }
                Incoming::Regular(raw) => {
                    if *awaiting_context {
                        *awaiting_context = false;
                        session.ipc.link.message(&Value::Array(vec![Value::Int(200)]), &Value::Undefined);
                    } else {
                        self.request(&session.ipc, &raw);
                    }
                }
                Incoming::Control(_) => {}
            }
        }
        false
    }

    #[cfg(windows)]
    fn handle_exthost(
        self: Arc<Self>,
        reader: &mut BufReader<TcpStream>,
        writer: Arc<WsWriter>,
        handshake: &mut Protocol,
        reconnection: bool,
        reconnection_token: String,
        initial_chunk: Vec<u8>,
    ) -> io::Result<()> {
        let (session, generation) = if reconnection {
            let (existing, seen_before) = {
                let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                (
                    sessions.exthosts.get(&reconnection_token).cloned(),
                    sessions.all_tokens.contains(&reconnection_token),
                )
            };
            let Some(session) = existing else {
                let reason = if seen_before {
                    "Unknown reconnection token (seen before)"
                } else {
                    "Unknown reconnection token (never seen)"
                };
                reject_ws(&writer, handshake, &reconnection_token, reason);
                return Ok(());
            };
            // Igual que VS Code: pausa al cliente, confirma handshake y reanuda contra el host vivo.
            let _ = writer.send_binary(&PAUSE_FRAME);
            let _ = writer.send_binary(&handshake.send_control(b"{}"));
            let Some(generation) = session.accept_reconnection(writer.clone()) else {
                reject_ws(&writer, handshake, &reconnection_token, "Unknown reconnection token (seen before)");
                return Ok(());
            };
            (session, generation)
        } else {
            {
                let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                if sessions.exthosts.contains_key(&reconnection_token) {
                    drop(sessions);
                    reject_ws(&writer, handshake, &reconnection_token, "Duplicate reconnection token");
                    return Ok(());
                }
            }
            let weak_shared = Arc::downgrade(&self);
            let exit_token = reconnection_token.clone();
            let on_exit = Box::new(move || {
                if let Some(shared) = weak_shared.upgrade() {
                    shared
                        .sessions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .exthosts
                        .remove(&exit_token);
                }
            });
            let session = match crate::exthost_relay::ExtHostSession::start(
                &self.exthost_entry,
                &self.data_dir,
                reconnection_token.clone(),
                writer.clone(),
                on_exit,
            ) {
                Ok(session) => session,
                Err(error) => {
                    eprintln!("[workbench] exthost ({}): fallo al iniciar: {error}", short_token(&reconnection_token));
                    writer.close();
                    return Err(error);
                }
            };
            let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            sessions.exthosts.insert(reconnection_token.clone(), session.clone());
            sessions.all_tokens.insert(reconnection_token.clone());
            (session, 1)
        };

        let disconnected = session.serve_client(reader, &writer, &initial_chunk, generation, self.timings.grace_time)?;
        if disconnected {
            self.dispose_exthost(&reconnection_token);
        }
        Ok(())
    }

    pub(super) fn request(&self, ipc: &Arc<Ipc>, raw: &[u8]) {
        let mut input = raw;
        let Ok(Value::Array(header)) = decode(&mut input) else { return };
        let number = |i: usize| header.get(i).and_then(Value::as_i64);
        let text = |i: usize| header.get(i).and_then(Value::as_str).unwrap_or("").to_owned();
        let (Some(kind), Some(id)) = (number(0), number(1)) else { return };
        match kind {
            100 => {
                let Ok(arg) = decode(&mut input) else { return };
                let (channel, command) = (text(2), text(3));
                let Some(target) = self.channels.get(&channel).cloned() else {
                    eprintln!("[workbench] canal sin implementar: {channel}.{command}");
                    return ipc.fail(id, &IpcError::new("Unknown channel", format!("Canal desconocido: {channel}")));
                };
                let ipc = ipc.clone();
                let lane = target.lane(&command, &arg).map(|key| (channel.clone(), key));
                let job = move || match target.call(&command, arg) {
                    Ok(value) => {
                        if let Some(held) = target.held(&command, &value) {
                            // Clave negativa: las del cliente no lo son.
                            ipc.active.lock().unwrap_or_else(|e| e.into_inner()).insert(-1 - id, held);
                        }
                        ipc.reply(201, id, &value);
                    }
                    Err(error) => {
                        // Que un archivo no exista es una respuesta normal, no un fallo.
                        if !error.name.contains("FileSystemError") {
                            eprintln!("[workbench] {channel}.{command}: {}", error.message);
                        }
                        ipc.fail(id, &error)
                    }
                };
                match lane {
                    Some(key) => self.lanes.run(key, Box::new(job)),
                    None => {
                        std::thread::spawn(job);
                    }
                }
            }
            102 => {
                let Ok(arg) = decode(&mut input) else { return };
                let (channel, event) = (text(2), text(3));
                let Some(target) = self.channels.get(&channel) else {
                    return eprintln!("[workbench] evento sin implementar: {channel}.{event}");
                };
                let weak = Arc::downgrade(ipc);
                let sink: EventSink = Arc::new(move |value| weak.upgrade().is_some_and(|ipc| ipc.reply(204, id, &value)));
                match target.listen(&event, arg, sink) {
                    Ok(subscription) => {
                        ipc.active.lock().unwrap_or_else(|e| e.into_inner()).insert(id, subscription);
                    }
                    Err(error) => eprintln!("[workbench] {channel}.{event}: {}", error.message),
                }
            }
            103 => {
                // Fuera del candado: soltar la suscripcion puede ejecutar codigo del canal.
                let subscription = ipc.active.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                drop(subscription);
            }
            _ => {}
        }
    }
}
