use std::{
    collections::{HashMap, HashSet},
    io::{self, Read},
    net::{IpAddr, SocketAddr, TcpStream},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::{Presence, valid_presence};

pub const DEFAULT_SOCIAL_PORT: u16 = 48_891;
pub fn parse_peer_address(raw:&str)->Result<SocketAddr,String>{
    let value=raw.trim_matches(|c:char|c.is_whitespace()||matches!(c,'\u{feff}'|'\u{200b}'|'"'|'\''));
    let value=value.strip_prefix("imlink://friend/").unwrap_or(value).trim_end_matches('/');
    let address=value.parse::<IpAddr>().map(|ip|SocketAddr::new(ip,DEFAULT_SOCIAL_PORT)).or_else(|_|value.parse::<SocketAddr>()).map_err(|_|crate::locale::tr("Нужен IP друга в LAN/VPN, например 26.12.34.56 или 100.90.80.70:48891").to_string())?;
    if address.port()==0||!is_private_or_local(address.ip()){return Err(crate::locale::tr("Укажи адрес друга в домашней сети, Radmin, Tailscale или Hamachi. Прямой интернет без VPN этим способом не поддерживается.").into())}
    Ok(address)
}
const SOCIAL_PORT_FALLBACKS: u16 = 8;
const PROTOCOL: u32 = 1;
const MAX_FRAME: usize = 128 * 1024;
const MAX_PENDING: usize = 64;
const MAX_CHAT: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GroupMemberWire {
    pub address: String,
    pub nickname: String,
}

#[derive(Debug, Clone,Serialize,Deserialize)]
pub struct IncomingSocialRequest {
    pub request_id: String,
    pub kind: String,
    pub sender_nickname: String,
    pub sender_ip: IpAddr,
    pub sender_profile_id: String,
    #[serde(default)]pub sender_social_port: Option<u16>,
    pub detail: String,
    pub group_id: String,
    pub group_name: String,
    pub group_members: Vec<GroupMemberWire>,
    pub received_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub message_id: String,
    pub conversation: String,
    pub sender_nickname: String,
    pub sender_ip: Option<IpAddr>,
    pub text: String,
    pub received_unix: u64,
    pub outgoing: bool,
    #[serde(default)] pub delivery: String,
}

#[derive(Debug, Clone)]
pub struct SocialEvent {
    pub kind: String,
    pub peer_ip: IpAddr,
    pub peer_nickname: String,
    pub detail: String,
    pub group_id: String,
    pub group_name: String,
    pub group_members: Vec<GroupMemberWire>,
    pub presence: Option<Presence>,
}

#[derive(Debug, Clone, Default)]
pub struct SocialState {
    pub(super) exchange: Arc<Mutex<Option<super::exchange::Exchange>>>,
    inbox: super::inbox::Inbox,
    chats: Arc<Mutex<Vec<ChatMessage>>>,
    events: Arc<Mutex<Vec<SocialEvent>>>,
    trusted_peers: Arc<Mutex<HashMap<IpAddr, String>>>,
    observed: Option<super::PeerStore>,
    trusted_groups: Arc<Mutex<HashSet<String>>>,
    trusted_group_members: Arc<Mutex<HashMap<String, HashSet<IpAddr>>>>,
    outgoing_friend_requests: Arc<Mutex<HashMap<String, IpAddr>>>,
    history_path: Arc<Mutex<Option<std::path::PathBuf>>>,
}

impl SocialState {
    pub fn with_history(path: std::path::PathBuf) -> Self {
        let mut state = Self::default();state.inbox=super::inbox::Inbox::load(path.with_file_name("social-inbox.json"));
        if let Ok(bytes) = std::fs::read(&path) {
            match serde_json::from_slice::<Vec<ChatMessage>>(&bytes) {
                Ok(mut messages) => { if messages.len() > MAX_CHAT { messages.drain(..messages.len()-MAX_CHAT); } *state.chats.lock().unwrap() = messages; },
                Err(_) => { let _ = crate::core::files::preserve_damaged(&path); }
            }
        }
        *state.history_path.lock().unwrap() = Some(path); state
    }

    fn save_history(&self) {
        if let Some(path) = self.history_path.lock().ok().and_then(|g|g.clone()) {
            if let Ok(guard) = self.chats.lock() {
                if let Ok(bytes) = serde_json::to_vec(&*guard) { let _ = crate::core::files::atomic_write(&path,&bytes); }
            }
        }
    }

    pub fn set_delivery(&self, id: &str, status: &str) {
        if let Ok(mut guard) = self.chats.lock() { if let Some(message) = guard.iter_mut().find(|m|m.message_id==id) {message.delivery=status.to_string();} }
        self.save_history();
    }

    pub fn peek_request(&self) -> Option<IncomingSocialRequest> {
        self.inbox.peek()
    }

    pub fn dismiss_request(&self, request_id: &str) -> bool {
        self.inbox.dismiss(request_id).unwrap_or(false)
    }

    pub fn get_request(&self, request_id: &str) -> Option<IncomingSocialRequest> {
        self.inbox.get(request_id)
    }
    pub fn request_count(&self)->usize{self.inbox.count()}
    pub fn decide_friend(&self,id:&str,accepted:bool)->io::Result<()>{self.inbox.decide(id,accepted)}

    pub fn chat_snapshot(&self, conversation: &str) -> Vec<ChatMessage> {
        self.chats.lock().map(|guard| guard.iter().filter(|item| item.conversation == conversation).cloned().collect()).unwrap_or_default()
    }

    pub fn push_outgoing_chat(&self, conversation: String, nickname: String, text: String) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let mut guard = self.chats.lock().expect("imlink chat lock");
        guard.push(ChatMessage {
            message_id: id.clone(),
            conversation,
            sender_nickname: nickname,
            sender_ip: None,
            text: sanitize_chat(&text),
            received_unix: now_unix(),
            outgoing: true,
            delivery: crate::locale::tr("Отправляется…").into(),
        });
        if guard.len() > MAX_CHAT { let drain = guard.len() - MAX_CHAT; guard.drain(0..drain); }
        drop(guard); self.save_history(); id
    }

    pub fn drain_events(&self) -> Vec<SocialEvent> {
        self.events.lock().map(|mut guard| guard.drain(..).collect()).unwrap_or_default()
    }

    pub fn with_peers(mut self, peers: super::PeerStore) -> Self {
        self.observed = Some(peers);
        self
    }

    pub fn trust_peer(&self, ip: IpAddr) { self.trust_contact(ip, ""); }

    pub fn trust_contact(&self, ip: IpAddr, profile: &str) {
        if !is_private_or_local(ip) { return; }
        if !profile.is_empty() {
            let previous = self.trusted_peers.lock().ok().and_then(|peers| peers.iter()
                .find_map(|(&known, id)| (id == profile && known != ip).then_some(known)));
            if let Some(old) = previous { self.move_contact(old, ip); }
        }
        let mut contacts = self.trusted_peers.lock().expect("trusted peers lock");
        let entry = contacts.entry(ip).or_default();
        if !profile.is_empty() { *entry = profile.to_owned(); }
    }

    // A one-way VPN can deliver chat while blocking our reverse probe. Keep
    // recorded consent in that case, but do not grant it to a different profile
    // if this address was reassigned. An announcement alone never grants access.
    fn profile_matches(&self, ip: IpAddr, claimed: &str) -> bool {
        let expected = self.trusted_peers.lock().ok().and_then(|peers| peers.get(&ip).cloned()).unwrap_or_default();
        if !expected.is_empty() && !claimed.is_empty() && expected != claimed { return false; }
        let observed = self.observed.as_ref().map(|peers| peers.identity_for_address(ip)).unwrap_or_default();
        observed.is_empty() || ((expected.is_empty() || observed == expected) && (claimed.is_empty() || observed == claimed))
    }

    pub fn untrust_peer(&self, ip: IpAddr) {
        if let Ok(mut peers) = self.trusted_peers.lock() { peers.remove(&ip); }
        if let Ok(mut groups) = self.trusted_group_members.lock() {
            for members in groups.values_mut() { members.remove(&ip); }
        }
    }

    pub fn move_contact(&self, old: IpAddr, new: IpAddr) {
        if old == new || !is_private_or_local(new) { return; }
        if let Ok(mut peers) = self.trusted_peers.lock() {
            if let Some(profile) = peers.remove(&old) { peers.insert(new, profile); }
        }
        if let Ok(mut groups) = self.trusted_group_members.lock() {
            for members in groups.values_mut() {
                if members.remove(&old) { members.insert(new); }
            }
        }
        let previous = format!("friend:{old}");
        let mut changed = false;
        if let Ok(mut chats) = self.chats.lock() {
            for message in chats.iter_mut().filter(|m| m.conversation == previous) {
                message.conversation = format!("friend:{new}");
                changed = true;
            }
        }
        if changed { self.save_history(); }
    }

    pub fn trust_group(&self, group_id: &str) {
        if valid_id(group_id) { self.trusted_groups.lock().expect("trusted groups lock").insert(group_id.to_string()); }
    }

    pub fn trust_group_peer(&self, group_id: &str, ip: IpAddr) {
        if valid_id(group_id) && is_private_or_local(ip) {
            self.trusted_groups.lock().expect("trusted groups lock").insert(group_id.to_string());
            self.trusted_group_members.lock().expect("trusted group members lock")
                .entry(group_id.to_string()).or_default().insert(ip);
        }
    }

    pub fn remember_friend_request(&self, request_id: &str, ip: IpAddr) {
        if valid_id(request_id) && is_private_or_local(ip) {
            self.outgoing_friend_requests.lock().expect("outgoing friend requests lock").insert(request_id.to_string(), ip);
        }
    }

    pub fn forget_friend_request(&self, id: &str) {
        if let Ok(mut requests) = self.outgoing_friend_requests.lock() { requests.remove(id); }
    }

    pub fn restore_friend_request(&self, request_id: &str, ip: IpAddr) {
        self.remember_friend_request(request_id, ip);
    }

    fn consume_friend_request(&self, request_id: &str, ip: IpAddr) -> bool {
        if !is_private_or_local(ip) { return false; }
        let Ok(mut guard) = self.outgoing_friend_requests.lock() else { return false; };
        // Correlate primarily by the unguessable request UUID. A friend may reply
        // through a different private adapter (Wi-Fi/Ethernet/Tailscale) than the
        // address used for the original request, so exact-IP matching is too brittle.
        if guard.remove(request_id).is_some() { true } else { false }
    }

    pub fn can_share_profile(&self, ip: IpAddr, profile: &str) -> bool {
        !profile.is_empty() && self.can_share_with(ip) && self.profile_matches(ip, profile)
    }

    pub fn can_share_with(&self, ip: IpAddr) -> bool {
        self.peer_is_trusted(ip) || (self.profile_matches(ip, "")
            && self.trusted_group_members.lock().map(|g| g.values().any(|members|members.contains(&ip))).unwrap_or(false))
    }

    pub fn is_trusted_peer(&self, ip: IpAddr) -> bool {
        self.peer_is_trusted(ip)
    }

    fn peer_is_trusted(&self, ip: IpAddr) -> bool {
        let trusted = self.trusted_peers.lock().is_ok_and(|contacts| contacts.contains_key(&ip));
        trusted && self.profile_matches(ip, "")
    }

    fn group_is_trusted(&self, group_id: &str) -> bool {
        self.trusted_groups.lock().map(|guard| guard.contains(group_id)).unwrap_or(false)
    }

    fn group_peer_is_trusted(&self, group_id: &str, ip: IpAddr) -> bool {
        self.profile_matches(ip, "") && self.trusted_group_members.lock().map(|guard| guard.get(group_id).is_some_and(|members| members.contains(&ip))).unwrap_or(false)
    }

    fn push_pending(&self, request: IncomingSocialRequest)->io::Result<()> {
        self.inbox.enqueue(request)
    }

    fn push_chat(&self, message: ChatMessage) {
        let mut guard = self.chats.lock().expect("imlink chat lock");
        if guard.iter().any(|item| item.message_id == message.message_id) { return; }
        guard.push(message);
        if guard.len() > MAX_CHAT { let drain = guard.len() - MAX_CHAT; guard.drain(0..drain); }
        drop(guard); self.save_history();
    }

    fn push_event(&self, event: SocialEvent) {
        let mut guard = self.events.lock().expect("imlink social event lock");
        if guard.len() >= MAX_PENDING { guard.remove(0); }
        guard.push(event);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum WireRequest {
    PackExchange { protocol: u32, recipient: String, return_port: Option<u16> },
    Probe { protocol: u32, nickname: String },
    FriendRequest { protocol: u32, request_id: String, nickname: String, presence: Presence },
    FriendStatus { protocol:u32,request_id:String,profile_id:String },
    FriendAccept { protocol: u32, request_id: String, nickname: String, presence: Presence },
    FriendDecline { protocol: u32, request_id: String, nickname: String },
    Chat { protocol: u32, message_id: String, nickname: String, text: String, group_id: String },
    GroupInvite { protocol: u32, request_id: String, nickname: String, group_id: String, group_name: String, members: Vec<GroupMemberWire> },
    SessionInvite { protocol: u32, request_id: String, nickname: String, group_id: String },
    JoinRequest { protocol: u32, request_id: String, nickname: String },
    JoinApproved { protocol: u32, request_id: String, nickname: String },
    WorldRequest { protocol: u32, request_id: String, nickname: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireResponse {
    ok: bool,
    error: String,
    presence: Option<Presence>,
    #[serde(default)]request_state:Option<String>,
}

pub fn start_social_server(
    port: u16,
    presence: Arc<Mutex<Presence>>,
    state: SocialState,
    enabled: Arc<AtomicBool>,
) -> io::Result<thread::JoinHandle<()>> {
    // Prefer the historical ImLink social port, but do not disable the whole
    // friends subsystem when that one port is already occupied by a stale
    // launcher process, VPN helper or another local service. Clients use the
    // same small fallback window when connecting.
    let listener = crate::network::bind_lan_listener(port)?;
    if let Ok(mut p) = presence.lock() { p.social_port = Some(listener.local_addr()?.port());p.social_revision=2; }
    let workers = Arc::new(());
    Ok(thread::spawn(move || loop {
        match listener.accept() {
            Ok((stream, from)) => {
                // Direct-IP friends are intentionally limited to private/local
                // addresses. Routed VLANs/subnets work; public Internet exposure
                // is not silently enabled by the launcher.
                if !enabled.load(Ordering::Relaxed) || !is_private_or_local(from.ip()) || Arc::strong_count(&workers) > 32 {
                    drop(stream);
                    continue;
                }
                let presence = Arc::clone(&presence);
                let state = state.clone();
                let worker = workers.clone();
                thread::spawn(move || { let _worker = worker; let _ = handle_client(stream, from, presence, state); });
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    }))
}

pub fn probe_peer(ip: IpAddr, port: u16, nickname: &str) -> io::Result<Presence> {
    let response = send(ip, port, &WireRequest::Probe {
        protocol: PROTOCOL,
        nickname: nickname.chars().take(48).collect(),
    })?;
    response.presence.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "peer did not return ImLink presence"))
}

pub fn probe_remote(address:SocketAddr,output:&std::path::Path)->Result<(),Box<dyn std::error::Error>>{
    let started=std::time::Instant::now();let presence=probe_peer(address.ip(),address.port(),"ImLink diagnostics")?;
    std::fs::create_dir_all(output)?;std::fs::write(output.join("result.json"),serde_json::to_vec_pretty(&serde_json::json!({"address":address,"nickname":presence.nickname,"profile_id":presence.profile_id,"social_port":presence.social_port,"social_revision":presence.social_revision,"advertised_addresses":presence.social_addresses,"our_local_addresses":crate::network::local_peer_addresses(),"elapsed_ms":started.elapsed().as_millis(),"friend_request_sent":false,"ok":true}))?)?;Ok(())
}

pub fn send_friend_request(ip: IpAddr, port: u16, nickname: &str, presence: &Presence) -> io::Result<String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    send_friend_request_with_id(ip,port,nickname,presence,&request_id)?;Ok(request_id)
}
pub fn send_friend_request_with_id(ip:IpAddr,port:u16,nickname:&str,presence:&Presence,request_id:&str)->io::Result<()>{
    if !valid_id(request_id){return Err(io::Error::other("Invalid invitation ID"))}
    let response = send_once(ip, port, &WireRequest::FriendRequest {
        protocol: PROTOCOL,
        request_id: request_id.to_string(),
        nickname: nickname.chars().take(48).collect(),
        presence: presence.clone(),
    })?;
    ensure_ok(response)?;
    Ok(())
}

pub fn friend_status(address:SocketAddr,id:&str,profile:&str)->io::Result<String>{let response=send_once(address.ip(),address.port(),&WireRequest::FriendStatus{protocol:PROTOCOL,request_id:id.into(),profile_id:profile.into()})?;if !response.ok{return Err(io::Error::other(response.error))}Ok(response.request_state.unwrap_or_else(||"unknown".into()))}
pub fn observe_friend_outcome(self_state: &SocialState,ip:IpAddr,id:&str,outcome:&str,presence:Presence){
    if !["accepted","declined"].contains(&outcome){return}if self_state.consume_friend_request(id,ip){self_state.push_event(SocialEvent{kind:format!("friend_{outcome}"),peer_ip:ip,peer_nickname:presence.nickname.clone(),detail:id.into(),group_id:String::new(),group_name:String::new(),group_members:vec![],presence:Some(presence)});}
}

pub fn send_friend_accept(ip: IpAddr, port: u16, request_id: &str, nickname: &str, presence: &Presence) -> io::Result<()> {
    ensure_ok(send(ip, port, &WireRequest::FriendAccept {
        protocol: PROTOCOL,
        request_id: request_id.to_string(),
        nickname: nickname.chars().take(48).collect(),
        presence: presence.clone(),
    })?)
}

pub fn send_friend_decline(ip: IpAddr, port: u16, request_id: &str, nickname: &str) -> io::Result<()> {
    ensure_ok(send(ip, port, &WireRequest::FriendDecline {
        protocol: PROTOCOL,
        request_id: request_id.to_string(),
        nickname: nickname.chars().take(48).collect(),
    })?)
}

pub fn send_chat(ip: IpAddr, port: u16, nickname: &str, text: &str, group_id: &str) -> io::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    send_chat_with_id(ip, port, nickname, text, group_id, &id)?; Ok(id)
}

pub fn send_chat_with_id(ip: IpAddr, port: u16, nickname: &str, text: &str, group_id: &str, id: &str) -> io::Result<()> {
    let clean = sanitize_chat(text);
    if clean.is_empty() || !valid_id(id) { return Err(io::Error::new(io::ErrorKind::InvalidInput,"empty chat message")); }
    let request=WireRequest::Chat{protocol:PROTOCOL,message_id:id.to_string(),nickname:nickname.chars().take(48).collect(),text:clean,group_id:group_id.chars().take(64).collect()};
    let mut last=None;
    for attempt in 0..3 {
        match send(ip, port, &request).and_then(ensure_ok) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Err(error),
            Err(error) => last = Some(error),
        }
        if attempt < 2 { thread::sleep(Duration::from_millis(200 * (attempt + 1))); }
    }
    Err(last.unwrap())
}

pub fn send_group_invite(ip: IpAddr, port: u16, nickname: &str, group_id: &str, group_name: &str, members: &[GroupMemberWire]) -> io::Result<String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let mut members = members.to_vec();
    members.truncate(16);
    ensure_ok(send(ip, port, &WireRequest::GroupInvite {
        protocol: PROTOCOL,
        request_id: request_id.clone(),
        nickname: nickname.chars().take(48).collect(),
        group_id: group_id.chars().take(64).collect(),
        group_name: group_name.chars().take(64).collect(),
        members,
    })?)?;
    Ok(request_id)
}

pub fn send_session_invite(ip: IpAddr, port: u16, nickname: &str) -> io::Result<String> {
    send_session_invite_with_group(ip, port, nickname, "")
}

pub fn send_group_session_invite(ip: IpAddr, port: u16, nickname: &str, group_id: &str) -> io::Result<String> {
    if !valid_id(group_id) { return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid group id")); }
    send_session_invite_with_group(ip, port, nickname, group_id)
}

fn send_session_invite_with_group(ip: IpAddr, port: u16, nickname: &str, group_id: &str) -> io::Result<String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    ensure_ok(send(ip, port, &WireRequest::SessionInvite {
        protocol: PROTOCOL, request_id: request_id.clone(), nickname: nickname.chars().take(48).collect(), group_id: group_id.to_string(),
    })?)?;
    Ok(request_id)
}

pub fn send_join_request(ip: IpAddr, port: u16, nickname: &str) -> io::Result<String> {
    send_simple_request(ip, port, nickname, "join_request")
}

pub fn send_join_approved(ip: IpAddr, port: u16, request_id: &str, nickname: &str) -> io::Result<()> {
    ensure_ok(send(ip, port, &WireRequest::JoinApproved {
        protocol: PROTOCOL,
        request_id: request_id.to_string(),
        nickname: nickname.chars().take(48).collect(),
    })?)
}

pub fn send_world_request(ip: IpAddr, port: u16, nickname: &str) -> io::Result<String> {
    send_simple_request(ip, port, nickname, "world_request")
}

fn send_simple_request(ip: IpAddr, port: u16, nickname: &str, kind: &str) -> io::Result<String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let request = match kind {
        "join_request" => WireRequest::JoinRequest { protocol: PROTOCOL, request_id: request_id.clone(), nickname: nickname.chars().take(48).collect() },
        "world_request" => WireRequest::WorldRequest { protocol: PROTOCOL, request_id: request_id.clone(), nickname: nickname.chars().take(48).collect() },
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "unsupported social request")),
    };
    ensure_ok(send(ip, port, &request)?)?;
    Ok(request_id)
}

fn handle_client(mut stream: TcpStream, from: SocketAddr, presence: Arc<Mutex<Presence>>, state: SocialState) -> io::Result<()> {
    // On Windows an accepted socket inherits nonblocking mode from its listener.
    // A split frame must wait for the rest of the payload, not close on WouldBlock.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    let request: WireRequest = read_json_frame(&mut stream)?;
    let local_presence = || presence.lock().map(|p| p.clone()).unwrap_or_default();
    match request {
        WireRequest::PackExchange { protocol, recipient, return_port } => {
            if protocol != PROTOCOL || recipient != local_presence().profile_id || return_port == Some(0) {
                return respond_error(&mut stream, "wrong_profile");
            }
            if !state.can_share_with(from.ip()) {
                return respond_error(&mut stream, "not_friends");
            }
            let exchange = state.exchange.lock().ok().and_then(|e| e.clone());
            let Some(exchange) = exchange else { return respond_error(&mut stream, "disabled") };
            respond_ok(&mut stream, Some(local_presence()))?;
            exchange.serve(stream, from.ip(), &recipient, &state, super::exchange::Ingress::Social(return_port))
        }
        WireRequest::Probe { protocol, nickname: _ } => {
            if protocol != PROTOCOL { return respond_error(&mut stream, "protocol mismatch"); }
            respond_ok(&mut stream, Some(local_presence()))
        }
        WireRequest::FriendStatus{protocol,request_id,profile_id}=>{
            if protocol!=PROTOCOL||!valid_id(&request_id)||profile_id.len()>64{return respond_error(&mut stream,"invalid status request")}
            write_json_frame(&mut stream,&WireResponse{ok:true,error:String::new(),presence:Some(local_presence()),request_state:Some(state.inbox.status(&request_id,&profile_id))})
        }
        WireRequest::FriendRequest { protocol, request_id, nickname, presence: remote_presence } => {
            if protocol != PROTOCOL || !valid_id(&request_id) || !valid_nickname(&nickname) || !valid_presence(&remote_presence) {
                return respond_error(&mut stream, "invalid friend request");
            }
            let result=state.push_pending(IncomingSocialRequest {
                request_id,
                kind: "friend_request".into(),
                sender_nickname: nickname,
                sender_ip: from.ip(),
                sender_profile_id: remote_presence.profile_id.clone(),
                sender_social_port: remote_presence.social_port,
                detail: format!("Minecraft {} · {}", remote_presence.minecraft_version, remote_presence.loader),
                group_id: String::new(), group_name: String::new(), group_members: Vec::new(),
                received_unix: now_unix(),
            });
            if let Err(error)=result{return respond_error(&mut stream,&crate::locale::formatted("Не удалось сохранить приглашение: {error}", &[], &[("error", format!("{}", error))]))}
            respond_ok(&mut stream, Some(local_presence()))
        }
        WireRequest::FriendAccept { protocol, request_id, nickname, presence: remote_presence } => {
            if protocol != PROTOCOL || !valid_id(&request_id) || !valid_nickname(&nickname) || !valid_presence(&remote_presence) { return respond_error(&mut stream, "invalid friend acceptance"); }
            if !state.consume_friend_request(&request_id, from.ip()) { return respond_error(&mut stream, "no matching outgoing friend request"); }
            state.push_event(SocialEvent {
                kind: "friend_accepted".into(), peer_ip: from.ip(), peer_nickname: nickname, detail: request_id,
                group_id: String::new(), group_name: String::new(), group_members: Vec::new(), presence: Some(remote_presence),
            });
            respond_ok(&mut stream, Some(local_presence()))
        }
        WireRequest::FriendDecline { protocol, request_id, nickname } => {
            if protocol != PROTOCOL || !valid_id(&request_id) || !valid_nickname(&nickname) { return respond_error(&mut stream, "invalid friend decline"); }
            if !state.consume_friend_request(&request_id, from.ip()) { return respond_error(&mut stream, "no matching outgoing friend request"); }
            state.push_event(SocialEvent {
                kind: "friend_declined".into(), peer_ip: from.ip(), peer_nickname: nickname, detail: request_id,
                group_id: String::new(), group_name: String::new(), group_members: Vec::new(), presence: None,
            });
            respond_ok(&mut stream, Some(local_presence()))
        }
        WireRequest::Chat { protocol, message_id, nickname, text, group_id } => {
            if protocol != PROTOCOL || !valid_id(&message_id) || !valid_nickname(&nickname) { return respond_error(&mut stream, "invalid chat message"); }
            if group_id.is_empty() {
                if !state.peer_is_trusted(from.ip()) { return respond_error(&mut stream, "chat requires mutual friendship"); }
            } else if !state.group_is_trusted(&group_id) || !state.group_peer_is_trusted(&group_id, from.ip()) {
                return respond_error(&mut stream, "unknown group member");
            }
            let text = sanitize_chat(&text);
            if text.is_empty() { return respond_error(&mut stream, "empty chat message"); }
            let conversation = if group_id.is_empty() { format!("friend:{}", from.ip()) } else { format!("group:{}", group_id) };
            state.push_chat(ChatMessage {
                message_id,
                conversation,
                sender_nickname: nickname,
                sender_ip: Some(from.ip()),
                text,
                received_unix: now_unix(),
                outgoing: false,
                delivery: crate::locale::tr("Получено").into(),
            });
            respond_ok(&mut stream, Some(local_presence()))
        }
        WireRequest::GroupInvite { protocol, request_id, nickname, group_id, group_name, mut members } => {
            if !state.peer_is_trusted(from.ip()) { return respond_error(&mut stream, "group invite requires mutual friendship"); }
            if protocol != PROTOCOL || !valid_id(&request_id) || !valid_id(&group_id) || !valid_nickname(&nickname) || group_name.trim().is_empty() || group_name.chars().count() > 64 || group_name.chars().any(char::is_control) {
                return respond_error(&mut stream, "invalid group invite");
            }
            members.retain(|m| m.address.parse::<IpAddr>().ok().is_some_and(is_private_or_local) && valid_nickname(&m.nickname));
            members.truncate(16);
            state.push_pending(IncomingSocialRequest {
                request_id,
                kind: "group_invite".into(), sender_nickname: nickname, sender_ip: from.ip(),
                sender_profile_id: String::new(), sender_social_port: None,
                detail: crate::locale::formatted("Группа «{}» · {} участников", &[format!("{}", group_name), format!("{}", members.len())], &[]),
                group_id, group_name, group_members: members, received_unix: now_unix(),
            })?;
            respond_ok(&mut stream, Some(local_presence()))
        }
        WireRequest::SessionInvite { protocol, request_id, nickname, group_id } => {
            let allowed = if group_id.is_empty() { state.peer_is_trusted(from.ip()) } else { state.group_is_trusted(&group_id) && state.group_peer_is_trusted(&group_id, from.ip()) };
            if !allowed { return respond_error(&mut stream, "request requires friendship or accepted group"); }
            push_simple_pending(&state, protocol, request_id, nickname, from.ip(), "session_invite", if group_id.is_empty() { crate::locale::tr("Приглашает тебя в свою текущую игровую сессию") } else { crate::locale::tr("Приглашает группу в свою текущую игровую сессию") })?;
            respond_ok(&mut stream, Some(local_presence()))
        }
        WireRequest::JoinRequest { protocol, request_id, nickname } => {
            if !state.peer_is_trusted(from.ip()) { return respond_error(&mut stream, "request requires mutual friendship"); }
            push_simple_pending(&state, protocol, request_id, nickname, from.ip(), "join_request", crate::locale::tr("Просит разрешение подключиться к твоей текущей сессии"))?;
            respond_ok(&mut stream, Some(local_presence()))
        }
        WireRequest::JoinApproved { protocol, request_id, nickname } => {
            if !state.peer_is_trusted(from.ip()) { return respond_error(&mut stream, "request requires mutual friendship"); }
            push_simple_pending(&state, protocol, request_id, nickname, from.ip(), "join_approved", crate::locale::tr("Разрешил подключиться к своей сессии"))?;
            respond_ok(&mut stream, Some(local_presence()))
        }
        WireRequest::WorldRequest { protocol, request_id, nickname } => {
            if !state.peer_is_trusted(from.ip()) { return respond_error(&mut stream, "request requires mutual friendship"); }
            push_simple_pending(&state, protocol, request_id, nickname, from.ip(), "world_request", crate::locale::tr("Просит отправить ему один из твоих локальных миров"))?;
            respond_ok(&mut stream, Some(local_presence()))
        }
    }
}

fn push_simple_pending(state: &SocialState, protocol: u32, request_id: String, nickname: String, ip: IpAddr, kind: &str, detail: &str) -> io::Result<()> {
    if protocol != PROTOCOL || !valid_id(&request_id) || !valid_nickname(&nickname) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid social request"));
    }
    state.push_pending(IncomingSocialRequest {
        request_id,
        kind: kind.into(),
        sender_nickname: nickname,
        sender_ip: ip,
        sender_profile_id: String::new(), sender_social_port: None,
        detail: detail.into(),
        group_id: String::new(), group_name: String::new(), group_members: Vec::new(),
        received_unix: now_unix(),
    })?;
    Ok(())
}

fn send(ip: IpAddr, port: u16, request: &WireRequest) -> io::Result<WireResponse> {
    if !is_private_or_local(ip) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "ImLink direct friends only accept private/local IP addresses"));
    }

    // Chat and session payloads go only to the route selected by resolve_contact.
    // In particular, never repeat them blindly on an unrelated fallback port.
    if !matches!(request, WireRequest::Probe { .. } | WireRequest::FriendAccept { .. } | WireRequest::FriendDecline { .. }) {
        return send_once(ip, port, request);
    }
    // A single occupied/broken TCP port used to surface as the cryptic
    // `failed to fill whole buffer` error. Try the same bounded fallback
    // window used by the server before giving up. This also makes ImLink
    // survive stale launcher instances and software that has grabbed 48891.
    let mut last_error = None;
    let started=std::time::Instant::now();
    for candidate in social_port_candidates(port) {
        if started.elapsed()>Duration::from_secs(8){break}
        match send_once(ip, candidate, request) {
            Ok(response) => return Ok(response),
            Err(err) => last_error = Some(err),
        }
    }
    let error=last_error.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotConnected,
            "ImLink social service is unavailable",
        )
    });
    Err(io::Error::new(error.kind(),crate::locale::formatted("ImLink {ip}:{port}: {error}. Оба клиента должны быть в одной VPN-сети, ImLink включён, а входящий TCP-порт {DEFAULT_SOCIAL_PORT} разрешён для приложения в Windows.", &[], &[("ip", format!("{}", ip)), ("port", format!("{}", port)), ("error", format!("{}", error)), ("DEFAULT_SOCIAL_PORT", format!("{}", DEFAULT_SOCIAL_PORT))])))
}

fn send_once(ip: IpAddr, port: u16, request: &WireRequest) -> io::Result<WireResponse> {
    if !is_private_or_local(ip) || port == 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, crate::locale::tr("Нет адресов ImLink")));
    }
    let addr = SocketAddr::new(ip, port);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(4)))?;
    stream.set_write_timeout(Some(Duration::from_secs(4)))?;
    write_json_frame(&mut stream, request)?;
    read_json_frame(&mut stream).map_err(|err| {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            io::Error::new(
                io::ErrorKind::ConnectionReset,
                "ImLink peer closed the social connection before replying",
            )
        } else {
            err
        }
    })
}

fn social_port_candidates(preferred: u16) -> impl Iterator<Item = u16> {
    // A peer's last advertised fallback port is not the base of its next
    // launch. Always include the protocol's stable base as well.
    let mut ports=vec![preferred];
    for base in [DEFAULT_SOCIAL_PORT,preferred]{for offset in 0..=SOCIAL_PORT_FALLBACKS{if let Some(p)=base.checked_add(offset*16){if !ports.contains(&p){ports.push(p);}}}}
    ports.into_iter()
}

fn ensure_ok(response: WireResponse) -> io::Result<()> {
    if response.ok { Ok(()) } else { Err(io::Error::new(io::ErrorKind::PermissionDenied, response.error)) }
}

fn respond_ok(stream: &mut TcpStream, presence: Option<Presence>) -> io::Result<()> {
    write_json_frame(stream, &WireResponse { ok: true, error: String::new(), presence,request_state:None })
}

fn respond_error(stream: &mut TcpStream, error: &str) -> io::Result<()> {
    write_json_frame(stream, &WireResponse { ok: false, error: error.to_string(), presence: None,request_state:None })
}

pub fn find_peer(routes:Vec<SocketAddr>,expected:&str,nickname:&str)->io::Result<(SocketAddr,Presence)>{
    let mut seen=HashSet::new();let routes=routes.into_iter().filter(|address|address.port()!=0&&is_private_or_local(address.ip())&&seen.insert(*address)).take(20).collect::<Vec<_>>();let first=*routes.first().ok_or_else(||io::Error::other(crate::locale::tr("Нет адресов ImLink")))?;
    let check=|address:SocketAddr,timeout:Duration|->io::Result<Presence>{let mut stream=TcpStream::connect_timeout(&address,timeout)?;stream.set_read_timeout(Some(timeout))?;stream.set_write_timeout(Some(timeout))?;write_json_frame(&mut stream,&WireRequest::Probe{protocol:PROTOCOL,nickname:nickname.into()})?;let reply:WireResponse=read_json_frame(&mut stream)?;let p=reply.presence.ok_or_else(||io::Error::other(crate::locale::tr("Нет статуса ImLink")))?;if !reply.ok||!valid_presence(&p)||(!expected.is_empty()&&p.profile_id!=expected){return Err(io::Error::other(crate::locale::tr("По этому адресу другой профиль ImLink")))}Ok(p)};
    if let Ok(p)=check(first,Duration::from_millis(400)){return Ok((first,p))}
    let (tx,rx)=std::sync::mpsc::channel();
    for address in routes{let tx=tx.clone();let expected=expected.to_string();let nickname=nickname.to_string();thread::spawn(move||{
        let result=(||{let response=send_once(address.ip(),address.port(),&WireRequest::Probe{protocol:PROTOCOL,nickname})?;let p=response.presence.ok_or_else(||io::Error::other(crate::locale::tr("Нет статуса ImLink")))?;if !response.ok||!valid_presence(&p)||(!expected.is_empty()&&p.profile_id!=expected){return Err(io::Error::other(crate::locale::tr("Другой профиль по адресу")))}Ok((address,p))})();let _=tx.send(result);
    });}
    drop(tx);let deadline=std::time::Instant::now()+Duration::from_secs(7);let mut last=None;
    while let Ok(result)=rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())){match result{Ok(pair)=>return Ok(pair),Err(e)=>last=Some(e)}}
    Err(io::Error::new(io::ErrorKind::NotConnected,crate::locale::formatted("Ни один проверенный адрес ImLink не ответил: {}", &[format!("{}", last.map(|e|e.to_string()).unwrap_or_else(||"таймаут".into()))], &[])))
}

/// Upgrade only after validating the profile on the connected social socket.
/// A pack frame has its own bounds and must never go through the chat decoder.
pub(super) fn open_pack_channel(stream: &mut TcpStream, recipient: &str, return_port: Option<u16>) -> io::Result<()> {
    write_json_frame(stream, &WireRequest::PackExchange {protocol: PROTOCOL, recipient: recipient.into(), return_port})?;
    let reply: WireResponse = read_json_frame(stream)?;
    if !reply.ok { return Err(io::Error::new(io::ErrorKind::PermissionDenied, reply.error)); }
    if !reply.presence.is_some_and(|p| p.profile_id == recipient && p.pack_duplex) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "wrong_profile"));
    }
    Ok(())
}

fn write_json_frame<T: Serialize>(stream: &mut TcpStream, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > MAX_FRAME { return Err(io::Error::new(io::ErrorKind::InvalidData, "social packet too large")); }
    crate::network::write_lan_frame(stream,&(bytes.len() as u32).to_be_bytes(),&bytes)
}

fn read_json_frame<T: for<'de> Deserialize<'de>>(stream: &mut TcpStream) -> io::Result<T> {
    let mut size = [0u8; 4];
    stream.read_exact(&mut size)?;
    let len = u32::from_be_bytes(size) as usize;
    if len == 0 || len > MAX_FRAME { return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid social packet size")); }
    let mut bytes = vec![0u8; len];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64 && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn valid_nickname(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 48 && !value.chars().any(char::is_control)
}

fn sanitize_chat(text: &str) -> String {
    text.trim().chars().filter(|c| !c.is_control() || *c == '\n').take(1024).collect()
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn is_private_or_local(ip: IpAddr) -> bool { super::is_private_or_local(ip) }

pub fn probe_pair(ip:IpAddr,output:&std::path::Path)->Result<(),Box<dyn std::error::Error>>{
    let enabled=Arc::new(AtomicBool::new(true));let a=SocialState::default();let b=SocialState::default();
    let pa=Arc::new(Mutex::new(Presence{nickname:"ImLink test Alice".into(),profile_id:uuid::Uuid::new_v4().to_string(),..Default::default()}));let pb=Arc::new(Mutex::new(Presence{nickname:"ImLink test Bob".into(),profile_id:uuid::Uuid::new_v4().to_string(),..Default::default()}));
    let _sa=start_social_server(0,pa.clone(),a.clone(),enabled.clone())?;let _sb=start_social_server(0,pb.clone(),b.clone(),enabled.clone())?;
    let ap=pa.lock().unwrap().social_port.unwrap();let bp=pb.lock().unwrap().social_port.unwrap();
    let presence=probe_peer(ip,bp,"ImLink test Alice")?;if presence.profile_id!=pb.lock().unwrap().profile_id{return Err(crate::locale::tr("Неверная идентичность тестового узла").into())}
    let request=send_friend_request(ip,bp,"ImLink test Alice",&pa.lock().unwrap().clone())?;a.remember_friend_request(&request,ip);
    let incoming=b.peek_request().ok_or(crate::locale::tr("Тестовое приглашение не получено"))?;
    if incoming.sender_social_port!=Some(ap){return Err(crate::locale::tr("Потерян обратный порт").into())}
    b.trust_peer(incoming.sender_ip);send_friend_accept(ip,ap,&request,"ImLink test Bob",&pb.lock().unwrap().clone())?;
    let event=a.drain_events().into_iter().find(|e|e.kind=="friend_accepted").ok_or(crate::locale::tr("Подтверждение не получено"))?;a.trust_peer(event.peer_ip);
    let first=send_chat(ip,bp,"ImLink test Alice","test A -> B","")?;let second=send_chat(ip,ap,"ImLink test Bob","test B -> A","")?;
    let received_a=a.chats.lock().unwrap().iter().any(|m|m.message_id==second);let received_b=b.chats.lock().unwrap().iter().any(|m|m.message_id==first);
    if !received_a||!received_b{return Err(crate::locale::tr("Двусторонний тест чата не пройден").into())}
    enabled.store(false,Ordering::SeqCst);std::fs::create_dir_all(output)?;
    std::fs::write(output.join("result.json"),serde_json::to_vec_pretty(&serde_json::json!({"address":ip,"two_separate_servers":true,"alice_port":ap,"bob_port":bp,"probe":true,"friend_request":true,"reverse_port_preserved":true,"friend_accept":true,"chat_a_to_b":received_b,"chat_b_to_a":received_a,"two_physical_computers":false}))?)?;Ok(())
}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn vpn_ranges_and_mapped_addresses_share_one_policy(){
        for ip in ["26.94.119.17","25.12.34.56","100.106.29.99","192.168.0.100","10.0.0.1","fd7a:115c:a1e0::1","::ffff:26.1.2.3"]{assert!(is_private_or_local(ip.parse().unwrap()),"{ip}");}
        for ip in ["8.8.8.8","1.1.1.1","100.128.0.1","100.63.255.255","::ffff:8.8.8.8"]{assert!(!is_private_or_local(ip.parse().unwrap()),"{ip}");}
    }
    #[test]fn copied_addresses_accept_whitespace_and_explicit_port(){
        assert_eq!(parse_peer_address("\u{feff} 26.12.34.56\r\n").unwrap(),"26.12.34.56:48891".parse().unwrap());assert_eq!(parse_peer_address("imlink://friend/100.90.80.70:48907/").unwrap().port(),48907);
        for input in ["8.8.8.8","26.1.2.3:0","http://evil","not an address"]{assert!(parse_peer_address(input).is_err());}
    }
    #[test]fn advertised_fallback_port_never_hides_the_stable_port(){let ports=social_port_candidates(DEFAULT_SOCIAL_PORT+128).collect::<Vec<_>>();assert_eq!(ports[0],DEFAULT_SOCIAL_PORT+128);assert!(ports.contains(&DEFAULT_SOCIAL_PORT));let unique=ports.iter().collect::<HashSet<_>>();assert_eq!(unique.len(),ports.len());}
    #[test]fn two_clients_exchange_invites_acceptance_and_bidirectional_chat(){let output=std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(uuid::Uuid::new_v4().to_string());probe_pair("127.0.0.1".parse().unwrap(),&output).unwrap();}
    #[test]fn acceptance_can_be_received_without_a_reverse_connection(){
        let enabled=Arc::new(AtomicBool::new(true));let sender=SocialState::default();let receiver=SocialState::default();let profile=uuid::Uuid::new_v4().to_string();let local=Presence{nickname:"Alice".into(),profile_id:profile.clone(),social_port:Some(1),..Default::default()};
        let remote=Arc::new(Mutex::new(Presence{nickname:"Bob".into(),profile_id:uuid::Uuid::new_v4().to_string(),..Default::default()}));let _server=start_social_server(0,remote.clone(),receiver.clone(),enabled.clone()).unwrap();let port=remote.lock().unwrap().social_port.unwrap();let ip="127.0.0.1".parse().unwrap();let endpoint=SocketAddr::new(ip,port);
        let id=uuid::Uuid::new_v4().to_string();sender.remember_friend_request(&id,ip);send_friend_request_with_id(ip,port,"Alice",&local,&id).unwrap();assert_eq!(friend_status(endpoint,&id,&profile).unwrap(),"pending");receiver.decide_friend(&id,true).unwrap();let outcome=friend_status(endpoint,&id,&profile).unwrap();assert_eq!(outcome,"accepted");observe_friend_outcome(&sender,ip,&id,&outcome,remote.lock().unwrap().clone());observe_friend_outcome(&sender,ip,&id,&outcome,remote.lock().unwrap().clone());assert_eq!(sender.drain_events().len(),1);enabled.store(false,Ordering::SeqCst);
    }
    #[test]
    fn one_way_chat_handles_split_frames_and_rejects_profile_mismatches() {
        use std::io::Write;
        let peers = super::super::PeerStore::default();
        let state = SocialState::default().with_peers(peers.clone());
        let ip = "127.0.0.1".parse().unwrap();
        state.trust_contact(ip, "alice");
        state.trust_group_peer("group", ip);
        let enabled = Arc::new(AtomicBool::new(true));
        let bob = Arc::new(Mutex::new(Presence { nickname: "Bob".into(), profile_id: "bob".into(), ..Default::default() }));
        let _server = start_social_server(0, bob.clone(), state.clone(), enabled.clone()).unwrap();
        let addr = SocketAddr::new(ip, bob.lock().unwrap().social_port.unwrap());
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let bytes = serde_json::to_vec(&serde_json::json!({
            "op":"chat", "protocol":PROTOCOL, "message_id":"old-client", "nickname":"Alice", "text":"hello", "group_id":""
        })).unwrap();
        let header = (bytes.len() as u32).to_be_bytes();
        stream.write_all(&header[..2]).unwrap();
        thread::sleep(Duration::from_millis(210));
        stream.write_all(&header[2..]).unwrap();
        stream.write_all(&bytes[..1]).unwrap();
        thread::sleep(Duration::from_millis(210));
        stream.write_all(&bytes[1..]).unwrap();
        assert!(read_json_frame::<WireResponse>(&mut stream).unwrap().ok);
        assert!(state.can_share_profile(ip, "alice"));
        assert!(!state.can_share_profile(ip, "other"));
        peers.upsert_direct(ip, Presence { profile_id: "other".into(), ..Default::default() });
        assert!(!state.can_share_with(ip));
        assert!(send_chat(ip, addr.port(), "Alice", "wrong", "").is_err());
        assert_eq!(state.chat_snapshot("friend:127.0.0.1").len(), 1);
        enabled.store(false, Ordering::SeqCst);
    }

    #[test]
    fn contact_migration_moves_trust_group_and_chat_together() {
        let state = SocialState::default();
        let old = "26.1.2.3".parse().unwrap();
        let new = "100.80.1.2".parse().unwrap();
        state.trust_peer(old);
        state.trust_group_peer("test", old);
        let id = state.push_outgoing_chat(format!("friend:{old}"), "Alice".into(), "test".into());
        state.move_contact(old, new);
        assert!(state.is_trusted_peer(new) && state.group_peer_is_trusted("test", new));
        assert!(!state.can_share_with(old));
        assert!(state.chat_snapshot(&format!("friend:{old}")).is_empty());
        assert_eq!(state.chat_snapshot(&format!("friend:{new}"))[0].message_id, id);
    }

    #[test]
    fn resolve_contact_and_chat_use_the_advertised_port() {
        let enabled = Arc::new(AtomicBool::new(true));
        let state = SocialState::default();
        let ip = "127.0.0.1".parse().unwrap();
        state.trust_peer(ip);
        let bob = Arc::new(Mutex::new(Presence { nickname: "Bob".into(), profile_id: "bob".into(), ..Default::default() }));
        let _server = start_social_server(0, bob.clone(), state.clone(), enabled.clone()).unwrap();
        let peers = super::super::PeerStore::default();
        let remote = bob.lock().unwrap().clone();
        peers.upsert_direct(ip, remote.clone());
        let (endpoint, _) = peers.resolve_contact(ip, "bob", "Alice").unwrap();
        assert_eq!(Some(endpoint.port()), remote.social_port);
        let id = send_chat(endpoint.ip(), endpoint.port(), "Alice", "hello", "").unwrap();
        assert_eq!(state.chat_snapshot("friend:127.0.0.1")[0].message_id, id);
        enabled.store(false, Ordering::SeqCst);
    }

    #[test]fn failed_endpoint_falls_back_only_to_the_same_profile(){
        let enabled=Arc::new(AtomicBool::new(true));let presence=Arc::new(Mutex::new(Presence{nickname:"Bob".into(),profile_id:uuid::Uuid::new_v4().to_string(),..Default::default()}));let state=SocialState::default();let _server=start_social_server(0,presence.clone(),state.clone(),enabled.clone()).unwrap();let good:SocketAddr=format!("127.0.0.1:{}",presence.lock().unwrap().social_port.unwrap()).parse().unwrap();let dead:SocketAddr="127.0.0.1:0".parse().unwrap();let expected=presence.lock().unwrap().profile_id.clone();assert_eq!(find_peer(vec![dead,good],&expected,"Alice").unwrap().0,good);assert!(find_peer(vec![good],"different-profile","Alice").is_err());assert_eq!(state.request_count(),0);enabled.store(false,Ordering::SeqCst);
    }
}
