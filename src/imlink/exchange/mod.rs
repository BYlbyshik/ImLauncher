//! Targeted, explicitly accepted .impack transfers over a trusted LAN route.
pub mod ui;
pub mod probe;
mod transport;
pub(super) use transport::Ingress;
#[cfg(test)]
mod tests;
use transport::{Channel, request_reply, refuse, explain, closed};
use std::{
    collections::HashMap, fs::{self, File, OpenOptions}, io::{self, Read, Seek, SeekFrom, Write},
    net::{IpAddr, SocketAddr, TcpStream}, path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}},
    thread, time::{Duration, Instant},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use crate::pack_link::{Recipe, portable};

const FRAME_LIMIT: usize = 16 * 1024 * 1024;
const FILE_LIMIT: u64 = 17 * 1024 * 1024 * 1024;
const LIFETIME: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Offer {
    pub protocol: u32,
    pub id: String,
    pub token: String,
    pub sender_profile: String,
    pub recipient_profile: String,
    pub nickname: String,
    pub port: u16,
    pub size: u64,
    pub sha512: String,
    pub recipe: Recipe,
}

#[derive(Clone, Debug)]
pub struct Incoming {
    pub offer: Offer,
    pub address: IpAddr,
    pub received: Instant,
    channel: Channel,
}
#[derive(Clone, Debug)]
struct Outgoing {
    offer: Offer,
    path: PathBuf,
    recipient: IpAddr,
    created: Instant,
    accepted: bool,
    sent: u64,
    state: String,
}
#[derive(Default, Debug)]
struct State {
    outgoing: HashMap<String, Outgoing>,
    incoming: Vec<Incoming>,
}
#[derive(Clone, Debug)]
pub struct Exchange {
    pub port: u16,
    state: Arc<Mutex<State>>,
    enabled: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    peers: Option<super::PeerStore>,
    profile: Arc<Mutex<super::Presence>>,
    connections: Arc<AtomicUsize>,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Offer { offer: Offer },
    Resume { id: String, token: String },
    Decision { id: String, token: String, accepted: bool },
    Read { id: String, token: String, offset: u64 },
    Complete { id: String, token: String },
}
#[derive(Serialize, Deserialize)]
struct Reply {
    ok: bool,
    #[serde(default)] error: String,
    #[serde(default)] remaining: u64,
}
impl Reply {
    fn ok() -> Self { Self { ok: true, error: String::new(), remaining: 0 } }
}

impl Exchange {
    pub fn start(enabled: Arc<AtomicBool>, trusted: super::social::SocialState, profile: Arc<Mutex<super::Presence>>, peers: Option<super::PeerStore>) -> io::Result<Self> {
        let listener = crate::network::bind_lan_listener(48894).or_else(|_| crate::network::bind_lan_listener(0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let service = Self {
            port, state: Arc::new(Mutex::new(State::default())), enabled, stopped: Arc::new(AtomicBool::new(false)),
            peers, profile: profile.clone(), connections: Arc::new(AtomicUsize::new(0)),
        };
        *trusted.exchange.lock().unwrap() = Some(service.clone());
        if let Ok(mut p) = profile.lock() {
            p.exchange_port = Some(port);
            p.pack_duplex = true;
        }
        let running = service.clone();
        thread::spawn(move || {
            while !running.stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, from)) if super::is_private_or_local(from.ip()) => {
                        // Limit blocked readers before spawning a worker. Reserve a
                        // few slots for small, explicit refusals on a busy server.
                        if running.connections.load(Ordering::Relaxed) >= 8 { continue; }
                        let service = running.clone();
                        let trusted = trusted.clone();
                        thread::spawn(move || {
                            let current = service.profile.lock().map(|p| p.profile_id.clone()).unwrap_or_default();
                            let _ = service.serve(stream, from.ip(), &current, &trusted, Ingress::Direct);
                        });
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(70)),
                    Err(_) => thread::sleep(Duration::from_millis(250)),
                }
            }
        });
        Ok(service)
    }

    pub fn pending(&self) -> Option<Incoming> {
        let mut state = self.state.lock().unwrap();
        state.incoming.retain(|entry| entry.received.elapsed() < LIFETIME);
        state.incoming.first().cloned()
    }
    pub fn remove(&self, id: &str) { self.state.lock().unwrap().incoming.retain(|entry| entry.offer.id != id); }
    pub fn status(&self, id: &str) -> Option<String> {
        self.state.lock().unwrap().outgoing.get(id).map(|value| {
            if value.created.elapsed() >= LIFETIME && matches!(value.state.as_str(), "waiting" | "accepted" | "sending") {
                "expired".into()
            } else { value.state.clone() }
        })
    }
    pub fn progress(&self, id: &str) -> f32 {
        self.state.lock().unwrap().outgoing.get(id)
            .map(|entry| entry.sent as f32 / entry.offer.size.max(1) as f32).unwrap_or_default()
    }
    pub fn cancel(&self, id: &str) {
        if let Some(outgoing) = self.state.lock().unwrap().outgoing.get_mut(id) {
            if matches!(outgoing.state.as_str(), "done" | "declined") { return; }
            outgoing.accepted = false;
            outgoing.state = "cancelled".into();
        }
    }
    pub fn stop(&self) { self.stopped.store(true, Ordering::Relaxed); }

    pub fn send_offer(&self, target: SocketAddr, recipient: &str, profile: &str, nickname: &str, path: PathBuf, recipe: Recipe) -> Result<String, String> {
        if !self.enabled.load(Ordering::Relaxed) { return Err(crate::locale::tr("Включи ImLink в настройках.").into()); }
        if !super::is_private_or_local(target.ip()) || target.port() == 0 { return Err(closed()); }
        let size = fs::metadata(&path).map_err(|e| e.to_string())?.len();
        let offer = Offer { protocol: 1, id: uuid::Uuid::new_v4().to_string(), token: uuid::Uuid::new_v4().to_string(),
            sender_profile: profile.into(), recipient_profile: recipient.into(), nickname: nickname.into(),
            port: self.port, size, sha512: digest(&path)?, recipe };
        validate(&offer)?;
        let id = offer.id.clone();
        {
            let mut state = self.state.lock().unwrap();
            state.outgoing.retain(|_, entry| entry.created.elapsed() < LIFETIME && !["done", "declined", "cancelled"].contains(&entry.state.as_str()));
            if state.outgoing.len() >= 8 { return Err(explain("busy")); }
            state.outgoing.insert(id.clone(), Outgoing { offer: offer.clone(), path, recipient: target.ip(), created: Instant::now(), accepted: false, sent: 0, state: "waiting".into() });
        }
        let request = Request::Offer { offer };
        let result = self.deliver(target, recipient, &id, &request);
        if let Err(error) = result {
            self.state.lock().unwrap().outgoing.remove(&id);
            return Err(error);
        }
        if crate::downloads::cancelled() {
            self.cancel(&id);
            return Err(crate::downloads::CANCELLED.into());
        }
        Ok(id)
    }

    pub fn decide(incoming: &Incoming, accepted: bool) -> Result<(), String> {
        incoming.command(&Request::Decision { id: incoming.offer.id.clone(), token: incoming.offer.token.clone(), accepted })
    }
    pub fn complete(incoming: &Incoming) -> Result<(), String> {
        incoming.command(&Request::Complete { id: incoming.offer.id.clone(), token: incoming.offer.token.clone() })
    }

    fn handle(&self, stream: &mut TcpStream, from: IpAddr, profile: &str, ingress: Ingress<'_>, trust: Option<&super::social::SocialState>) -> io::Result<()> {
        let request: Request = match read_frame(stream) {
            Ok(request) => request,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => return refuse(stream, "invalid"),
            Err(error) => return Err(error),
        };
        if let Ingress::Return(grant) = ingress {
            match &request {
                Request::Decision { id, .. } | Request::Read { id, .. } | Request::Complete { id, .. } if id == grant => {}
                _ => return refuse(stream, "wrong_profile"),
            }
        }
        if !self.enabled.load(Ordering::Relaxed) || self.stopped.load(Ordering::Relaxed) { return refuse(stream, "disabled"); }
        if let Request::Resume { id, token } = &request {
            let channel = {
                let state = self.state.lock().unwrap();
                state.incoming.iter().find(|i| matches!(ingress,Ingress::Social(_))
                    && i.address == from && i.offer.id == *id && i.offer.token == *token
                    && i.offer.recipient_profile == profile && i.received.elapsed() < LIFETIME
                    && trust.is_some_and(|t|t.can_share_profile(from, &i.offer.sender_profile)))
                    .map(|i|i.channel.clone())
            };
            let Some(channel) = channel else { return refuse(stream, "expired") };
            write_frame(stream, &Reply::ok())?;
            return channel.attach(stream, ingress);
        }
        if let Request::Offer { offer } = &request {
            if offer.recipient_profile != profile ||
                !trust.is_some_and(|t| t.can_share_profile(from, &offer.sender_profile)) {
                return refuse(stream, "wrong_profile");
            }
            if validate(offer).is_err() { return refuse(stream, "invalid"); }
        }
        let result = (|| -> Result<Option<(PathBuf, Offer, u64)>, String> {
            let mut state = self.state.lock().map_err(|_| "Transfer state unavailable")?;
            match request {
                Request::Resume { .. } => return Err("expired".into()),
                Request::Offer { offer } => {
                    if self.peers.as_ref().is_some_and(|peers| peers.verified_snapshot().iter().any(|peer| peer.address.ip() == from && !peer.presence.profile_id.is_empty() && peer.presence.profile_id != offer.sender_profile)) {
                        return Err("wrong_profile".into());
                    }
                    state.incoming.retain(|entry| entry.received.elapsed() < LIFETIME);
                    if let Some(entry) = state.incoming.iter_mut().find(|entry| entry.offer.id == offer.id) {
                        if entry.address != from || entry.offer.token != offer.token || entry.offer.sender_profile != offer.sender_profile
                            || entry.offer.sha512 != offer.sha512 || entry.offer.recipe != offer.recipe {
                            return Err("wrong_profile".into());
                        }
                        entry.channel.attach(stream, ingress).map_err(|e|e.to_string())?;
                    } else {
                        if state.incoming.len() >= 8 { return Err("busy".into()); }
                        let channel = Channel::default();
                        channel.attach(stream, ingress).map_err(|e|e.to_string())?;
                        state.incoming.push(Incoming { offer, address: from, received: Instant::now(), channel });
                    }
                }
                Request::Decision { id, token, accepted } => {
                    let entry = authorize(&mut state, &id, &token, from)?;
                    if !accepted && entry.state == "declined" { return Ok(None); }
                    if ["done", "cancelled", "declined"].contains(&entry.state.as_str()) { return Err("This offer has ended".into()); }
                    entry.accepted = accepted;
                    entry.created = Instant::now();
                    entry.state = if accepted { "accepted" } else { "declined" }.into();
                }
                Request::Read { id, token, offset } => {
                    let entry = authorize(&mut state, &id, &token, from)?;
                    if !entry.accepted || offset > entry.offer.size { return Err("The receiver must accept this offer first".into()); }
                    entry.sent = offset;
                    entry.state = "sending".into();
                    entry.created = Instant::now();
                    return Ok(Some((entry.path.clone(), entry.offer.clone(), offset)));
                }
                Request::Complete { id, token } => {
                    let entry = authorize(&mut state, &id, &token, from)?;
                    if entry.state == "done" { return Ok(None); }
                    if !entry.accepted { return Err("No accepted transfer".into()); }
                    entry.accepted = false;
                    entry.state = "done".into();
                }
            }
            Ok(None)
        })();
        match result {
            Err(error) => write_frame(stream, &Reply { ok: false, error, remaining: 0 }),
            Ok(None) => write_frame(stream, &Reply::ok()),
            Ok(Some((path, offer, offset))) => {
                let Ok(mut file) = File::open(path) else { return refuse(stream, "changed") };
                if !file.metadata().is_ok_and(|m| m.len() == offer.size) || file.seek(SeekFrom::Start(offset)).is_err() {
                    return refuse(stream, "changed");
                }
                write_frame(stream, &Reply { ok: true, remaining: offer.size - offset, error: String::new() })?;
                let mut buffer = [0u8; 128 * 1024];
                let mut remaining = offer.size - offset;
                while remaining > 0 {
                    if !self.enabled.load(Ordering::Relaxed) || self.stopped.load(Ordering::Relaxed) ||
                        !self.state.lock().unwrap().outgoing.get_mut(&offer.id).is_some_and(|entry| {
                            if !entry.accepted || entry.created.elapsed() >= LIFETIME { return false; }
                            entry.created = Instant::now();
                            true
                        }) {
                        return Err(io::Error::other("Transfer cancelled by sender"));
                    }
                    let limit = remaining.min(buffer.len() as u64) as usize;
                    let count = file.read(&mut buffer[..limit])?;
                    if count == 0 { return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Shared file ended")); }
                    stream.write_all(&buffer[..count])?;
                    remaining -= count as u64;
                    if let Some(entry) = self.state.lock().unwrap().outgoing.get_mut(&offer.id) {
                        entry.sent = offer.size - remaining;
                    }
                }
                Ok(())
            }
        }
    }
}

fn authorize<'a>(state: &'a mut State, id: &str, token: &str, from: IpAddr) -> Result<&'a mut Outgoing, String> {
    let entry = state.outgoing.get_mut(id).ok_or("Unknown transfer")?;
    if entry.recipient != from || entry.offer.token != token || entry.created.elapsed() >= LIFETIME {
        return Err("Expired or unauthorized transfer".into());
    }
    Ok(entry)
}
fn validate(offer: &Offer) -> Result<(), String> {
    if offer.protocol != 1 || uuid::Uuid::parse_str(&offer.id).is_err() || uuid::Uuid::parse_str(&offer.token).is_err()
        || uuid::Uuid::parse_str(&offer.sender_profile).is_err() || uuid::Uuid::parse_str(&offer.recipient_profile).is_err()
        || offer.port == 0 || offer.size == 0 || offer.size > FILE_LIMIT || offer.sha512.len() != 128
        || !offer.sha512.chars().all(|c| c.is_ascii_hexdigit()) || offer.nickname.chars().count() > 64 {
        return Err("Invalid pack offer".into());
    }
    super::super::pack_link::validate(&offer.recipe)
}

pub fn receive(incoming: &Incoming, cache: &Path, cancelled: &Arc<AtomicBool>, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    if incoming.received.elapsed() >= LIFETIME { return Err(explain("expired")); }
    if cancelled.load(Ordering::Relaxed) { return Err(crate::downloads::CANCELLED.into()); }
    validate(&incoming.offer)?;
    Exchange::decide(incoming, true)?;
    fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let partial = cache.join(format!("{}.partial", incoming.offer.sha512));
    let target = cache.join(format!("{}.impack", incoming.offer.sha512));
    if target.is_file() {
        if digest(&target)? == incoming.offer.sha512 {
            if portable::inspect(&target)? != incoming.offer.recipe { return Err(explain("invalid")); }
            progress(incoming.offer.size, incoming.offer.size);
            return Ok(target);
        }
        fs::remove_file(&target).map_err(|e|e.to_string())?;
    }
    let mut last_error = String::new();
    for attempt in 0..4 {
        if cancelled.load(Ordering::Relaxed) { return Err(crate::downloads::CANCELLED.into()); }
        crate::downloads::check()?;
        let mut done = fs::metadata(&partial).map(|meta| meta.len()).unwrap_or(0);
        if done > incoming.offer.size { fs::remove_file(&partial).map_err(|e| e.to_string())?; done = 0; }
        if done < incoming.offer.size {
            let request = Request::Read { id: incoming.offer.id.clone(), token: incoming.offer.token.clone(), offset: done };
            let attempt_result = (|| -> Result<(), String> {
                let (mut stream, response, reusable) = incoming.request(&request)?;
                if response.remaining != incoming.offer.size - done { return Err("Invalid resumed transfer size".into()); }
                let mut output = OpenOptions::new().create(true).append(true).open(&partial).map_err(|e| e.to_string())?;
                let mut buffer = [0u8; 128 * 1024];
                progress(done, incoming.offer.size);
                while done < incoming.offer.size {
                    if cancelled.load(Ordering::Relaxed) { return Err(crate::downloads::CANCELLED.into()); }
                    crate::downloads::check()?;
                    let limit = (incoming.offer.size - done).min(buffer.len() as u64) as usize;
                    let count = stream.read(&mut buffer[..limit]).map_err(|e| transport::describe(&e))?;
                    if count == 0 { return Err(closed()); }
                    output.write_all(&buffer[..count]).map_err(|e| e.to_string())?;
                    done += count as u64;
                    progress(done, incoming.offer.size);
                }
                output.sync_all().map_err(|e| e.to_string())?;
                if reusable { incoming.channel.put_back(stream); }
                Ok(())
            })();
            if let Err(error) = attempt_result {
                last_error = error;
                if cancelled.load(Ordering::Relaxed) { return Err(last_error); }
                thread::sleep(Duration::from_millis(350 * (attempt + 1)));
                continue;
            }
        }
        if digest(&partial)? != incoming.offer.sha512 {
            fs::remove_file(&partial).map_err(|e| e.to_string())?;
            last_error = "Archive checksum mismatch".into();
            continue;
        }
        let recipe = portable::inspect(&partial)?;
        if recipe != incoming.offer.recipe {
            return Err("Archive does not match the offered contents".into());
        }
        fs::rename(&partial, &target).map_err(|e| e.to_string())?;
        return Ok(target);
    }
    Err(last_error)
}

pub fn digest(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Sha512::new();
    let mut buffer = [0u8; 128 * 1024];
    loop {
        crate::downloads::check()?;
        let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 { break; }
        hash.update(&buffer[..count]);
    }
    Ok(hex::encode(hash.finalize()))
}
fn connect(address: SocketAddr) -> Result<TcpStream, String> {
    if !super::is_private_or_local(address.ip()) || address.port() == 0 {return Err(closed())}
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(4)).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}
fn send(address: SocketAddr, request: &Request) -> Result<Reply, String> {
    let mut stream = connect(address)?;
    request_reply(&mut stream, request).map_err(|e| transport::describe(&e))
}
fn write_frame(stream: &mut TcpStream, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > FRAME_LIMIT { return Err(io::Error::other("Transfer frame too large")); }
    crate::network::write_lan_frame(stream, &(bytes.len() as u32).to_be_bytes(), &bytes)
}
fn read_frame<T: serde::de::DeserializeOwned>(stream: &mut TcpStream) -> io::Result<T> {
    let mut size = [0u8; 4];
    stream.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if size == 0 || size > FRAME_LIMIT { return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid pack frame size")); }
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
