//! A new client can use the already reachable social port in both directions.
//! Old peers continue using one request per connection to their exchange port.
use super::*;

#[derive(Clone, Copy)]
pub(in crate::imlink) enum Ingress<'a> {
    Direct,
    Social(Option<u16>),
    Return(&'a str),
}

#[derive(Clone, Debug, Default)]
pub(super) struct Channel(Arc<Mutex<ChannelState>>, Arc<std::sync::Condvar>);

#[derive(Debug, Default)]
struct ChannelState {
    socket: Option<TcpStream>,
    duplex: bool,
    social_port: Option<u16>,
}

impl Channel {
    pub(super) fn attach(&self, stream: &TcpStream, ingress: Ingress<'_>) -> io::Result<()> {
        if let Ingress::Social(port) = ingress {
            let mut slot = self.0.lock().unwrap();
            slot.socket = Some(stream.try_clone()?);
            slot.social_port = port;
            slot.duplex = true;
            self.1.notify_one();
        }
        Ok(())
    }

    fn take(&self) -> Option<TcpStream> {
        let slot = self.0.lock().unwrap();
        let (mut slot, _) = self
            .1
            .wait_timeout_while(slot, Duration::from_secs(2), |s| {
                s.duplex && s.socket.is_none()
            })
            .unwrap();
        slot.socket.take()
    }

    pub(super) fn put_back(&self, stream: TcpStream) {
        self.0.lock().unwrap().socket.get_or_insert(stream);
    }
}

pub(super) fn closed() -> String {
    crate::locale::tr(
        "Соединение прервалось. Проверь VPN и обнови ImLauncher на обоих компьютерах.",
    )
    .into()
}

pub(super) fn explain(code: &str) -> String {
    match code {
        "not_friends" => crate::locale::tr("Друг не подтвердил дружбу для этого адреса. Проверьте раздел «Друзья и LAN» на обоих компьютерах."),
        "disabled" => crate::locale::tr("Друг отключил ImLink. Попроси его включить сеть в лаунчере."),
        "busy" => crate::locale::tr("Канал передачи занят. Повтори через несколько секунд."),
        "wrong_profile" | "This offer belongs to another profile" | "Friend identity changed; reconnect before sharing" =>
            crate::locale::tr("Не совпал профиль друга. Обнови подключение перед отправкой."),
        "changed" => crate::locale::tr("Файл сборки изменился или недоступен. Создай его заново."),
        "expired" => crate::locale::tr("Приглашение истекло. Отправь сборку ещё раз."),
        "Unknown transfer" | "This offer has ended" | "Expired or unauthorized transfer" | "No accepted transfer" =>
            crate::locale::tr("Друг отменил передачу или приглашение устарело."),
        _ => crate::locale::tr("Не удалось прочитать приглашение. Обнови ImLauncher на обоих компьютерах."),
    }.into()
}

pub(super) fn describe(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => explain(&error.to_string()),
        io::ErrorKind::InvalidData => explain("invalid"),
        _ => closed(),
    }
}

pub(super) fn refuse(stream: &mut TcpStream, code: &str) -> io::Result<()> {
    write_frame(
        stream,
        &Reply {
            ok: false,
            error: code.into(),
            remaining: 0,
        },
    )
}

pub(super) fn request_reply(stream: &mut TcpStream, request: &Request) -> io::Result<Reply> {
    write_frame(stream, request)?;
    let reply: Reply = read_frame(stream)?;
    if !reply.ok {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, reply.error));
    }
    Ok(reply)
}

fn socket(address: SocketAddr) -> io::Result<TcpStream> {
    connect(address).map_err(|e| io::Error::new(io::ErrorKind::NotConnected, e))
}

impl Exchange {
    pub(in crate::imlink) fn serve(
        &self,
        mut stream: TcpStream,
        from: IpAddr,
        profile: &str,
        trusted: &super::super::social::SocialState,
        ingress: Ingress<'_>,
    ) -> io::Result<()> {
        // Winsock can inherit FIONBIO from a polling listener. read_exact must
        // tolerate the 4-byte length and multi-MB preview arriving in pieces.
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        let _ = stream.set_nodelay(true);
        let count = self.connections.fetch_add(1, Ordering::SeqCst);
        struct Slot<'a>(&'a AtomicUsize);
        impl Drop for Slot<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let _guard = Slot(&self.connections);
        let refusal =
            if !self.enabled.load(Ordering::Relaxed) || self.stopped.load(Ordering::Relaxed) {
                Some("disabled")
            } else if !trusted.can_share_with(from) {
                Some("not_friends")
            } else if count >= 4 {
                Some("busy")
            } else {
                None
            };
        if let Some(reason) = refusal {
            // Drain one bounded frame without deserializing untrusted data.
            // Closing with pending input can discard the reply on Windows.
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut header = [0; 4];
            stream.read_exact(&mut header)?;
            let n = u32::from_be_bytes(header) as usize;
            if n <= FRAME_LIMIT {
                io::copy(&mut (&mut stream).take(n as u64), &mut io::sink())?;
            }
            return refuse(&mut stream, reason);
        }
        self.handle(&mut stream, from, profile, ingress, Some(trusted))
    }

    pub(super) fn deliver(
        &self,
        target: SocketAddr,
        recipient: &str,
        id: &str,
        request: &Request,
    ) -> Result<(), String> {
        let social = self.peers.as_ref().and_then(|peers| {
            peers
                .verified_snapshot()
                .into_iter()
                .find(|p| {
                    p.address.ip() == target.ip()
                        && p.presence.profile_id == recipient
                        && p.presence.pack_duplex
                })
                .and_then(|p| p.presence.social_port)
        });
        let return_port = self.profile.lock().ok().and_then(|p| p.social_port);
        // Keep the same offer ID and token on retry. Never retry a refusal.
        for attempt in 0..3 {
            crate::downloads::check()?;
            if !self.enabled.load(Ordering::Relaxed) {
                return Err(explain("disabled"));
            }
            let duplex = social.filter(|_| attempt < 2);
            let result = (|| -> io::Result<TcpStream> {
                let mut stream = socket(SocketAddr::new(
                    target.ip(),
                    duplex.unwrap_or(target.port()),
                ))?;
                if duplex.is_some() {
                    super::super::social::open_pack_channel(&mut stream, recipient, return_port)?;
                }
                request_reply(&mut stream, request)?;
                Ok(stream)
            })();
            match result {
                Ok(stream) => {
                    if let Some(port) = duplex {
                        let this = self.clone();
                        let grant = id.to_owned();
                        thread::spawn(move || {
                            this.maintain_channel(
                                stream,
                                SocketAddr::new(target.ip(), port),
                                &grant,
                            )
                        });
                    }
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied || attempt == 2 => {
                    return Err(describe(&e));
                }
                Err(_) => thread::sleep(Duration::from_millis(300 * (attempt + 1))),
            }
        }
        Err(closed())
    }

    // A VPN can be reachable in only one direction. If a reader pauses or
    // disconnects, restore the original channel without enqueuing a new offer.
    fn maintain_channel(&self, stream: TcpStream, target: SocketAddr, grant: &str) {
        self.serve_return(stream, target.ip(), grant);
        for delay in [250, 500, 1000, 2000, 4000] {
            if !matches!(
                self.status(grant).as_deref(),
                Some("waiting" | "accepted" | "sending")
            ) {
                return;
            }
            thread::sleep(Duration::from_millis(delay));
            if !self.enabled.load(Ordering::Relaxed) || self.stopped.load(Ordering::Relaxed) {
                return;
            }
            let (profile, token) = {
                let state = self.state.lock().unwrap();
                let Some(entry) = state.outgoing.get(grant) else {
                    return;
                };
                if !matches!(entry.state.as_str(), "waiting" | "accepted" | "sending")
                    || entry.created.elapsed() >= LIFETIME
                {
                    return;
                }
                (
                    entry.offer.recipient_profile.clone(),
                    entry.offer.token.clone(),
                )
            };
            let Ok(mut next) = socket(target) else {
                continue;
            };
            let port = self.profile.lock().ok().and_then(|p| p.social_port);
            let result = super::super::social::open_pack_channel(&mut next, &profile, port)
                .and_then(|_| {
                    request_reply(
                        &mut next,
                        &Request::Resume {
                            id: grant.into(),
                            token,
                        },
                    )
                });
            match result {
                Ok(_) => self.serve_return(next, target.ip(), grant),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return,
                Err(_) => continue,
            }
        }
    }

    fn serve_return(&self, mut stream: TcpStream, from: IpAddr, grant: &str) {
        // The friend need not open an inbound connection to the sender.
        // Idle waiting is bounded by the lifetime of this particular grant.
        while self.enabled.load(Ordering::Relaxed)
            && !self.stopped.load(Ordering::Relaxed)
            && matches!(
                self.status(grant).as_deref(),
                Some("waiting" | "accepted" | "sending")
            )
        {
            if stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .is_err()
            {
                break;
            }
            match stream.peek(&mut [0u8; 1]) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if stream
                .set_read_timeout(Some(Duration::from_secs(30)))
                .is_err()
                || self
                    .handle(&mut stream, from, "", Ingress::Return(grant), None)
                    .is_err()
            {
                break;
            }
        }
    }
}

impl Incoming {
    pub(super) fn request(&self, request: &Request) -> Result<(TcpStream, Reply, bool), String> {
        // An interrupted download drops its stream. Give a one-way sender
        // time to reconnect before trying a separate reverse connection.
        for _ in 0..2 {
            let Some(mut stream) = self.channel.take() else {
                break;
            };
            match request_reply(&mut stream, request) {
                Ok(reply) => return Ok((stream, reply, true)),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Err(describe(&e)),
                Err(_) => {}
            }
        }
        let social = self.channel.0.lock().unwrap().social_port;
        for attempt in 0..2 {
            let via = social.filter(|_| attempt == 0);
            let result = (|| -> io::Result<_> {
                let mut stream = socket(SocketAddr::new(
                    self.address,
                    via.unwrap_or(self.offer.port),
                ))?;
                if via.is_some() {
                    super::super::social::open_pack_channel(
                        &mut stream,
                        &self.offer.sender_profile,
                        None,
                    )?;
                }
                let reply = request_reply(&mut stream, request)?;
                Ok((stream, reply, false))
            })();
            match result {
                Ok(response) => return Ok(response),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied || attempt == 1 => {
                    return Err(describe(&e));
                }
                Err(_) => thread::sleep(Duration::from_millis(250)),
            }
        }
        Err(closed())
    }

    pub(super) fn command(&self, request: &Request) -> Result<(), String> {
        let (stream, _, reusable) = self.request(request)?;
        if reusable && matches!(request, Request::Decision { accepted: true, .. }) {
            self.channel.put_back(stream);
        }
        Ok(())
    }
}
