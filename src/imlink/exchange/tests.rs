use super::*;
use crate::{
    core::models::LoaderKind,
    imlink::{PeerStore, Presence, social::SocialState},
    pack_link::{Export, RecipeFile, Source},
};
use std::net::Ipv4Addr;
use uuid::Uuid;

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

struct Client {
    service: Exchange,
    presence: Presence,
    peers: PeerStore,
    friends: SocialState,
}

impl Client {
    fn new(name: &str) -> Self {
        let mut presence = Presence {
            nickname: name.into(),
            profile_id: Uuid::new_v4().to_string(),
            ..Default::default()
        };
        let peers = PeerStore::with_identity(presence.profile_id.clone());
        let friends = SocialState::default();
        let profile = Arc::new(Mutex::new(presence.clone()));
        let service = Exchange::start(
            Arc::new(AtomicBool::new(true)),
            friends.clone(),
            profile.clone(),
            Some(peers.clone()),
        )
        .unwrap();
        presence.exchange_port = Some(service.port);
        *profile.lock().unwrap() = presence.clone();
        Self {
            service,
            presence,
            peers,
            friends,
        }
    }

    fn trust(&self, other: &Self) {
        self.friends.trust_peer(LOCAL);
        self.peers.upsert_direct(LOCAL, other.presence.clone());
    }

    fn address(&self) -> SocketAddr {
        SocketAddr::new(LOCAL, self.service.port)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.service.stop();
    }
}

// Simulate online entries without fetching anything. Only the .impack itself
// travels between clients. The preview includes embedded thumbnail data.
fn pack(dir: &Path) -> (PathBuf, Recipe) {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    let image = image::RgbImage::from_fn(48, 48, |x, y| {
        image::Rgb([(x * y) as u8, (x ^ y) as u8, (x + y) as u8])
    });
    let mut png = io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let icon = URL_SAFE_NO_PAD.encode(png.into_inner());
    let files = (0..126)
        .map(|n| RecipeFile {
            path: format!("mods/project-{n}.jar"),
            size: 1,
            sha512: hex::encode(Sha512::digest([n as u8])),
            source: Some(Source {
                project: format!("project-{n}"),
                version: format!("version-{n}"),
                url: format!(
                    "https://cdn.modrinth.com/data/project-{n}/versions/version-{n}/mod.jar"
                ),
                version_name: "1.2.0".into(),
                title: format!("Project {n}"),
                icon: icon.clone(),
            }),
            inline: None,
        })
        .collect();
    let recipe = Recipe {
        format: 1,
        name: "LAN · 126".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderKind::NeoForge,
        loader_version: Some("21.1.268".into()),
        resource_pack_order: vec![],
        legacy_shader_pack: None,
        files,
    };
    let export = Export {
        directory: dir.to_owned(),
        recipe,
        excluded: vec![],
        lookup_warning: None,
    };
    let path = portable::create(&export, dir).unwrap();
    (path, export.recipe)
}

#[test]
fn large_offer_with_split_header_and_body_is_delivered_once() {
    let alice = Client::new("Alice");
    let bob = Client::new("Bob");
    alice.trust(&bob);
    bob.trust(&alice);
    let dir = tempfile::tempdir().unwrap();
    let (path, recipe) = pack(dir.path());
    let id = alice
        .service
        .send_offer(
            bob.address(),
            &bob.presence.profile_id,
            &alice.presence.profile_id,
            &alice.presence.nickname,
            path.clone(),
            recipe,
        )
        .unwrap();
    let incoming = bob.service.pending().unwrap();
    assert_eq!(incoming.offer.id, id);
    assert_eq!(incoming.offer.recipe.files.len(), 126);
    assert_eq!(
        incoming.offer.recipe.loader_version.as_deref(),
        Some("21.1.268")
    );

    // A lost ACK can cause a replay. Pause longer than the 70 ms accept
    // poll, so the receiver must wait for the rest of the header and body.
    let request = Request::Offer {
        offer: incoming.offer.clone(),
    };
    let bytes = serde_json::to_vec(&request).unwrap();
    assert!(bytes.len() > 128 * 1024);
    let header = (bytes.len() as u32).to_be_bytes();
    let mut socket = connect(bob.address()).unwrap();
    socket.write_all(&header[..1]).unwrap();
    thread::sleep(Duration::from_millis(180));
    socket.write_all(&header[1..]).unwrap();
    socket.write_all(&bytes[..43]).unwrap();
    thread::sleep(Duration::from_millis(180));
    for chunk in bytes[43..].chunks(8192) {
        socket.write_all(chunk).unwrap();
    }
    let reply: Reply = read_frame(&mut socket).unwrap();
    assert!(reply.ok, "{}", reply.error);
    let cancel = Arc::new(AtomicBool::new(false));
    let received = receive(&incoming, &dir.path().join("cache"), &cancel, |_, _| {}).unwrap();
    assert_eq!(fs::read(path).unwrap(), fs::read(received).unwrap());
    Exchange::complete(&incoming).unwrap();
    assert_eq!(alice.service.status(&id).as_deref(), Some("done"));
    bob.service.remove(&id);
    assert!(bob.service.pending().is_none());
}

#[test]
fn wrong_profiles_and_untrusted_senders_receive_explicit_refusals() {
    let alice = Client::new("Alice");
    let bob = Client::new("Bob");
    alice.trust(&bob);
    bob.trust(&alice);
    let dir = tempfile::tempdir().unwrap();
    let (path, recipe) = pack(dir.path());
    let offer = Offer {
        protocol: 1,
        id: Uuid::new_v4().to_string(),
        token: Uuid::new_v4().to_string(),
        sender_profile: alice.presence.profile_id.clone(),
        recipient_profile: bob.presence.profile_id.clone(),
        nickname: alice.presence.nickname.clone(),
        port: alice.service.port,
        size: fs::metadata(&path).unwrap().len(),
        sha512: digest(&path).unwrap(),
        recipe,
    };
    validate(&offer).unwrap();
    let rejected = |offer| {
        let mut socket = connect(bob.address()).unwrap();
        write_frame(&mut socket, &Request::Offer { offer }).unwrap();
        // A dropped TCP connection is not a rejection acknowledgement.
        let reply: Reply = read_frame(&mut socket).unwrap();
        assert!(!reply.ok && !reply.error.trim().is_empty());
        assert!(bob.service.pending().is_none());
    };
    rejected(Offer {
        recipient_profile: Uuid::new_v4().to_string(),
        ..offer.clone()
    });
    rejected(Offer {
        sender_profile: Uuid::new_v4().to_string(),
        ..offer.clone()
    });
    bob.friends.untrust_peer(LOCAL);
    rejected(offer);
}

#[test]
fn legacy_and_duplex_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    probe::run(dir.path(), None).unwrap();
}

#[test]
fn a_truncated_reply_is_retried_with_the_same_offer_id() {
    let alice = Client::new("Alice");
    let bob = Client::new("Bob");
    alice.trust(&bob);
    bob.trust(&alice);
    let dir = tempfile::tempdir().unwrap();
    let (path, recipe) = pack(dir.path());
    let listener = std::net::TcpListener::bind((LOCAL, 0)).unwrap();
    let target = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut ids = Vec::new();
        for n in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let Request::Offer { offer } = read_frame(&mut stream).unwrap() else {
                panic!()
            };
            ids.push((offer.id, offer.token));
            if n == 0 {
                stream.write_all(&[0, 0]).unwrap();
            } else {
                write_frame(&mut stream, &Reply::ok()).unwrap();
            }
        }
        assert_eq!(ids[0], ids[1]);
        ids.remove(0).0
    });
    let id = alice
        .service
        .send_offer(
            target,
            &bob.presence.profile_id,
            &alice.presence.profile_id,
            "Alice",
            path,
            recipe,
        )
        .unwrap();
    assert_eq!(server.join().unwrap(), id);
}
