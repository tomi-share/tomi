//! Independent implementation of `spec/contacts-v1.md`, written from the text of the specification and
//! from the primitives crates only (`curve25519-dalek`, `sha2`, `hkdf`, `chacha20poly1305`,
//! `ed25519-dalek`, `x25519-dalek`), on top of `pairing_reference.rs` (CPace, sealing, devices).
//!
//! It shares **no code** with `tomi-core`: the vectors of `spec/vectors/contacts-v1/` are produced and
//! checked with it. Milestone 3 (the core) is then checked against the same bytes. Included with
//! `#[path]` by `tests/contacts_vectors.rs` and `examples/gen_contacts_vectors.rs`, next to
//! `pairing_reference.rs` (module name `pairing_reference`).

#![allow(dead_code)]

use std::collections::BTreeSet;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};
use hkdf::Hkdf;
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{json, Value};
use sha2::Sha256;

use super::pairing_reference as p;
use p::{arr, h, seq, sha256, unhex, uuid16, xc_open, xc_seal, Device};

pub const CONTACT_VERSION: u8 = 0xC1;
pub const OFFER_FORMAT: u32 = 1;
pub const OFFER_ENVELOPE_MAX: usize = 16_384;
pub const MANIFEST_PADDED_MAX: usize = 12_288;
pub const MAX_RECIPIENTS: usize = 20;
pub const OFFER_TTL_MS: u64 = 604_800_000;
pub const DAY_MS: u64 = 86_400_000;
pub const MAX_FILE: u64 = 26_214_400;
pub const MAX_OFFER_BYTES: u64 = 104_857_600;

pub fn verify(pk: &[u8; 32], msg: &[u8], sig: &[u8]) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(pk) else {
        return false;
    };
    let Ok(sig) = <[u8; 64]>::try_from(sig) else {
        return false;
    };
    vk.verify_strict(msg, &Signature::from_bytes(&sig)).is_ok()
}

fn signed(signer: &Device, tbs: Vec<u8>) -> Vec<u8> {
    let mut wire = tbs.clone();
    wire.extend(signer.sign(&tbs));
    wire
}

fn label(l: &str) -> Vec<u8> {
    let mut v = l.as_bytes().to_vec();
    v.push(0);
    v
}

// ---------------------------------------------------------------------------
// Device set (§3)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetEntry {
    pub ed: [u8; 32],
    pub x: [u8; 32],
    pub flags: u8,
}

pub fn entry(d: &Device, flags: u8) -> SetEntry {
    SetEntry {
        ed: d.ed_pk,
        x: d.x_pk,
        flags,
    }
}

/// The wire form, entries written **in the order given** (the caller sorts, or not, for a failure case).
pub fn device_set_raw(
    signer: &Device,
    space_id: &str,
    n: u64,
    issued_at: u64,
    entries: &[SetEntry],
) -> Vec<u8> {
    let mut tbs = label("tomi/contact/v1/sig/device-set");
    tbs.extend(uuid16(space_id));
    tbs.extend(n.to_be_bytes());
    tbs.extend(issued_at.to_be_bytes());
    tbs.extend(signer.ed_pk);
    tbs.extend((entries.len() as u32).to_be_bytes());
    for e in entries {
        tbs.extend(e.ed);
        tbs.extend(e.x);
        tbs.push(e.flags);
    }
    signed(signer, tbs)
}

pub fn device_set(
    signer: &Device,
    space_id: &str,
    n: u64,
    issued_at: u64,
    entries: &[SetEntry],
) -> Vec<u8> {
    let mut sorted = entries.to_vec();
    sorted.sort_by_key(|e| e.ed);
    device_set_raw(signer, space_id, n, issued_at, &sorted)
}

#[derive(Clone, Debug)]
pub struct ParsedSet {
    pub space_id: [u8; 16],
    pub n: u64,
    pub issued_at: u64,
    pub signer: [u8; 32],
    pub entries: Vec<SetEntry>,
    pub wire: Vec<u8>,
}

/// §3.2, in order.
pub fn parse_device_set(b: &[u8]) -> Result<ParsedSet, &'static str> {
    let lab = label("tomi/contact/v1/sig/device-set");
    let fixed = lab.len() + 16 + 8 + 8 + 32 + 4;
    if b.len() < fixed + 64 || !b.starts_with(&lab) {
        return Err("malformed_statement");
    }
    let mut o = lab.len();
    let space_id: [u8; 16] = arr(&b[o..o + 16]);
    o += 16;
    let n = u64::from_be_bytes(arr(&b[o..o + 8]));
    o += 8;
    let issued_at = u64::from_be_bytes(arr(&b[o..o + 8]));
    o += 8;
    let signer: [u8; 32] = arr(&b[o..o + 32]);
    o += 32;
    let count = u32::from_be_bytes(arr(&b[o..o + 4])) as usize;
    o += 4;
    if !(1..=64).contains(&count) || b.len() != fixed + 65 * count + 64 {
        return Err("malformed_statement");
    }
    const MAX: u64 = (1 << 53) - 1;
    if n == 0 || n > MAX || issued_at > MAX {
        return Err("malformed_statement");
    }
    let mut entries = Vec::new();
    for _ in 0..count {
        entries.push(SetEntry {
            ed: arr(&b[o..o + 32]),
            x: arr(&b[o + 32..o + 64]),
            flags: b[o + 64],
        });
        o += 65;
    }
    if !entries.windows(2).all(|w| w[0].ed < w[1].ed) {
        return Err("malformed_statement");
    }
    if !entries.iter().any(|e| e.ed == signer) {
        return Err("malformed_statement");
    }
    if !verify(&signer, &b[..o], &b[o..]) {
        return Err("invalid_signature");
    }
    Ok(ParsedSet {
        space_id,
        n,
        issued_at,
        signer,
        entries,
        wire: b.to_vec(),
    })
}

#[derive(Clone, Debug)]
pub struct Accepted {
    pub n: u64,
    pub entries: Vec<SetEntry>,
    pub wire: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Replaced the accepted set (the first one included).
    Accepted,
    /// Same statement again.
    Noop,
    /// Older than the accepted set.
    Stale,
    /// The link is suspended (a fork, both branches signed by accepted devices).
    Suspended(&'static str),
    /// Not applied, and never trusted: a newer statement without continuity (§3.3 step 3).
    Ignored(&'static str),
}

/// §3.3. `prev = None` means "from the exchange": the signer must be the anchor.
pub fn accept(
    space_id: &[u8; 16],
    anchor: &[u8; 32],
    prev: Option<&Accepted>,
    wire: &[u8],
) -> Result<(Outcome, Option<Accepted>), &'static str> {
    let s = parse_device_set(wire)?;
    if &s.space_id != space_id {
        return Err("space_mismatch");
    }
    let new = Accepted {
        n: s.n,
        entries: s.entries.clone(),
        wire: s.wire.clone(),
    };
    let Some(a) = prev else {
        // From the exchange: only the anchor may have signed.
        return if s.signer == *anchor {
            Ok((Outcome::Accepted, Some(new)))
        } else {
            Err("untrusted_signer")
        };
    };
    // Replays are judged first, whoever signed them (§3.3 step 2).
    if s.n < a.n {
        return Ok((Outcome::Stale, None));
    }
    if s.n == a.n && a.wire == new.wire {
        return Ok((Outcome::Noop, None));
    }
    if !a.entries.iter().any(|e| e.ed == s.signer) {
        return Ok((Outcome::Ignored("no_continuity"), None));
    }
    if s.n == a.n {
        return Ok((Outcome::Suspended("fork"), None));
    }
    Ok((Outcome::Accepted, Some(new)))
}

/// §3.3 step 5: a suspended link (a fork between `a` and `b`) resumes when a statement above both,
/// signed by a device that **both branches** list, arrives.
pub fn heal(
    space_id: &[u8; 16],
    a: &Accepted,
    b: &Accepted,
    wire: &[u8],
) -> Result<Accepted, &'static str> {
    let s = parse_device_set(wire)?;
    if &s.space_id != space_id {
        return Err("space_mismatch");
    }
    let both =
        |k: &[u8; 32]| a.entries.iter().any(|e| e.ed == *k) && b.entries.iter().any(|e| e.ed == *k);
    if s.n <= a.n.max(b.n) {
        return Err("stale");
    }
    if !both(&s.signer) {
        return Err("no_continuity");
    }
    Ok(Accepted {
        n: s.n,
        entries: s.entries,
        wire: s.wire,
    })
}

// ---------------------------------------------------------------------------
// Safety code (§4.5)
// ---------------------------------------------------------------------------

pub fn pin(space_id: &str, anchor: &[u8; 32]) -> Vec<u8> {
    let mut v = uuid16(space_id).to_vec();
    v.extend(anchor);
    v
}

pub fn safety_code(pin_a: &[u8], pin_b: &[u8]) -> String {
    let (lo, hi) = if pin_a <= pin_b {
        (pin_a, pin_b)
    } else {
        (pin_b, pin_a)
    };
    let lab = label("tomi/contact/v1/safety-code");
    let d = sha256(&[&lab, lo, hi]);
    let n = u128::from_be_bytes(arr(&d[..16])) % 10u128.pow(20);
    let s = format!("{n:020}");
    s.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// Exchange (§4)
// ---------------------------------------------------------------------------

pub fn xchg_ci(relay_authority: &str, channel_id: &str) -> Vec<u8> {
    p::lv_cat(&[
        b"tomi/contact/v1/xchg-ci",
        relay_authority.as_bytes(),
        channel_id.as_bytes(),
    ])
}

fn ad(l: &str) -> Vec<u8> {
    let mut v = label(l);
    v.push(CONTACT_VERSION);
    v
}

pub fn xchg_ada() -> Vec<u8> {
    ad("tomi/contact/v1/xchg-inviter")
}

pub fn xchg_adb() -> Vec<u8> {
    ad("tomi/contact/v1/xchg-joiner")
}

pub fn xchg_commit(sid: &[u8], ya: &[u8]) -> [u8; 32] {
    sha256(&[b"tomi/contact/v1/xchg-commit", &[0], sid, ya])
}

pub fn xchg_sas(isk: &[u8]) -> u32 {
    let s8 = p::kdf(isk, "tomi/contact/v1/hkdf/xchg-sas", 8);
    (u64::from_be_bytes(arr(&s8)) % 1_000_000) as u32
}

pub fn xchg_keys(isk: &[u8]) -> p::Keys {
    p::Keys {
        k_i: arr(&p::kdf(isk, "tomi/contact/v1/hkdf/xchg-inviter", 32)),
        k_j: arr(&p::kdf(isk, "tomi/contact/v1/hkdf/xchg-joiner", 32)),
    }
}

pub fn xchg_aad(t: u8, sid: &[u8]) -> Vec<u8> {
    let mut v = label("tomi/contact/v1/aad/xchg");
    v.push(CONTACT_VERSION);
    v.push(t);
    v.extend_from_slice(sid);
    v
}

/// `(inviter key?, counter)` of a sealed contact frame type.
pub fn xchg_sealing(t: u8) -> Option<(bool, u32)> {
    match t {
        0x03 => Some((true, 0)),
        0x06 => Some((true, 1)),
        0x04 => Some((false, 0)),
        0x05 => Some((false, 1)),
        _ => None,
    }
}

pub fn xchg_seal(keys: &p::Keys, t: u8, sid: &[u8], body: &[u8]) -> Vec<u8> {
    let (inv, n) = xchg_sealing(t).expect("sealed type");
    let k = if inv { &keys.k_i } else { &keys.k_j };
    xc_seal(k, &p::nonce(n), &xchg_aad(t, sid), body)
}

pub fn xchg_open(keys: &p::Keys, t: u8, sid: &[u8], boxed: &[u8]) -> Option<Vec<u8>> {
    let (inv, n) = xchg_sealing(t)?;
    let k = if inv { &keys.k_i } else { &keys.k_j };
    xc_open(k, &p::nonce(n), &xchg_aad(t, sid), boxed)
}

pub fn xchg_frame(t: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![CONTACT_VERSION, t];
    v.extend_from_slice(payload);
    v
}

pub fn hello_body(
    space_id: &str,
    device_set_wire: &[u8],
    name: &str,
    mode: u8,
    reverify: Option<u8>,
    proof: Option<&[u8]>,
) -> Vec<u8> {
    let sid = uuid16(space_id);
    let md = [mode];
    let mut parts: Vec<(u8, &[u8])> = vec![
        (0x01, &sid),
        (0x02, device_set_wire),
        (0x03, name.as_bytes()),
        (0x04, &md),
    ];
    let rv = [reverify.unwrap_or(0)];
    if reverify.is_some() {
        parts.push((0x05, &rv));
    }
    if let Some(pr) = proof {
        parts.push((0x06, pr));
    }
    p::tlv(&parts)
}

pub fn confirm_body() -> Vec<u8> {
    p::tlv(&[(0x01, &[0x01])])
}

/// Reads a TLV list (pairing-v1.md §6.2): tags strictly increasing, truncated list = failure,
/// unknown tag `0x80..` critical.
pub fn read_tlv(body: &[u8], known: &[u8]) -> Result<Vec<(u8, Vec<u8>)>, &'static str> {
    let mut o = 0;
    let mut last: Option<u8> = None;
    let mut out = Vec::new();
    while o < body.len() {
        if o + 3 > body.len() {
            return Err("pairing_failed");
        }
        let tag = body[o];
        let len = u16::from_be_bytes([body[o + 1], body[o + 2]]) as usize;
        o += 3;
        if o + len > body.len() {
            return Err("pairing_failed");
        }
        if last.is_some_and(|l| tag <= l) {
            return Err("pairing_failed");
        }
        last = Some(tag);
        if !known.contains(&tag) && tag >= 0x80 {
            return Err("pairing_unsupported");
        }
        out.push((tag, body[o..o + len].to_vec()));
        o += len;
    }
    Ok(out)
}

/// What a hello is bound to (§4.4): the session and the role of its sender (0 inviter, 1 joiner).
#[derive(Clone, Copy)]
pub struct ProofCtx {
    pub sid: [u8; 16],
    pub ya: [u8; 32],
    pub yb: [u8; 32],
    pub sender_role: u8,
}

/// The anchor's signature over the session: proves it holds the anchor key *now*, in *this* exchange.
pub fn session_proof(anchor: &Device, space_id: &[u8; 16], c: &ProofCtx) -> Vec<u8> {
    anchor.sign(&proof_message(space_id, c))
}

pub fn proof_message(space_id: &[u8; 16], c: &ProofCtx) -> Vec<u8> {
    let mut m = label("tomi/contact/v1/sig/xchg-proof");
    m.push(c.sender_role);
    m.extend(c.sid);
    m.extend(c.ya);
    m.extend(c.yb);
    m.extend(space_id);
    m
}

#[derive(Debug)]
pub struct Hello {
    pub space_id: [u8; 16],
    pub set: ParsedSet,
    pub name: String,
    pub mode: u8,
    pub reverify: bool,
}

/// Reads a `ContactHello` (§4.4). `own_space` refuses a link to oneself.
pub fn read_hello(
    body: &[u8],
    own_space: &[u8; 16],
    ctx: &ProofCtx,
) -> Result<Hello, &'static str> {
    let tags = read_tlv(body, &[0x01, 0x02, 0x03, 0x04, 0x05, 0x06])?;
    let get = |t: u8| tags.iter().find(|(x, _)| *x == t).map(|(_, v)| v.clone());
    let space = get(0x01).ok_or("pairing_failed")?;
    let set = get(0x02).ok_or("pairing_failed")?;
    let name = get(0x03).ok_or("pairing_failed")?;
    let mode = get(0x04).ok_or("pairing_failed")?;
    if space.len() != 16 || mode.len() != 1 || mode[0] > 1 {
        return Err("pairing_failed");
    }
    let name = String::from_utf8(name).map_err(|_| "pairing_failed")?;
    let chars = name.chars().count();
    if !(1..=64).contains(&chars) || name.chars().any(char::is_control) {
        return Err("pairing_failed");
    }
    let set = parse_device_set(&set).map_err(|_| "pairing_failed")?;
    if set.space_id != space[..] {
        return Err("pairing_failed");
    }
    if &set.space_id == own_space {
        return Err("self_link");
    }
    let proof = get(0x06).ok_or("pairing_failed")?;
    if !verify(&set.signer, &proof_message(&set.space_id, ctx), &proof) {
        return Err("pairing_failed");
    }
    let reverify = match get(0x05) {
        None => false,
        Some(v) if v.len() == 1 => v[0] == 1,
        Some(_) => return Err("pairing_failed"),
    };
    Ok(Hello {
        space_id: set.space_id,
        set,
        name,
        mode: mode[0],
        reverify,
    })
}

/// What a contact machine does with the first frame it receives (§4.4): any first byte other than
/// `0xC1` is `pairing_unsupported`. A `PAIR_VERSION = 1` machine does the mirror image.
pub fn contact_first_frame(frame: &[u8]) -> Result<(u8, &[u8]), &'static str> {
    match frame {
        [CONTACT_VERSION, t, rest @ ..] => Ok((*t, rest)),
        [_, _, ..] => Err("pairing_unsupported"),
        _ => Err("pairing_failed"),
    }
}

pub fn pairing_first_frame(frame: &[u8]) -> Result<(u8, &[u8]), &'static str> {
    match frame {
        [1, t, rest @ ..] => Ok((*t, rest)),
        [_, _, ..] => Err("pairing_unsupported"),
        _ => Err("pairing_failed"),
    }
}

#[derive(Clone)]
pub struct Exchange {
    pub relay_authority: String,
    pub channel_id: String,
    pub ranks: [u16; 2],
    pub sid: [u8; 16],
    pub ya: [u8; 32],
    pub yb: [u8; 32],
}

pub struct ExchangeValues {
    pub prs: [u8; 4],
    pub ci: Vec<u8>,
    pub gen_str: Vec<u8>,
    pub ya_pub: [u8; 32],
    pub yb_pub: [u8; 32],
    pub commit: [u8; 32],
    pub isk: [u8; 64],
    pub keys: p::Keys,
    pub sas: u32,
}

pub fn exchange_values(e: &Exchange) -> ExchangeValues {
    let prs = p::prs(e.ranks);
    let ci = xchg_ci(&e.relay_authority, &e.channel_id);
    let gen_str = p::generator_string(&prs, &ci, &e.sid);
    let g = p::generator(&gen_str);
    let ya_pub = p::share(&e.ya, &g);
    let yb_pub = p::share(&e.yb, &g);
    let k = p::scalar_mult_vfy(&e.ya, &yb_pub);
    let isk = p::isk(&e.sid, &k, &ya_pub, &xchg_ada(), &yb_pub, &xchg_adb());
    ExchangeValues {
        prs,
        ci,
        gen_str,
        ya_pub,
        yb_pub,
        commit: xchg_commit(&e.sid, &ya_pub),
        keys: xchg_keys(&isk),
        sas: xchg_sas(&isk),
        isk,
    }
}

/// The ISK a **pairing** session would derive from the very same code, `sid`, `ya` and `yb`.
pub fn pairing_isk(e: &Exchange) -> [u8; 64] {
    let prs = p::prs(e.ranks);
    let ci = p::ci(&e.relay_authority, &e.channel_id);
    let g = p::generator(&p::generator_string(&prs, &ci, &e.sid));
    let ya_pub = p::share(&e.ya, &g);
    let yb_pub = p::share(&e.yb, &g);
    let k = p::scalar_mult_vfy(&e.ya, &yb_pub);
    p::isk(&e.sid, &k, &ya_pub, &p::ada(), &yb_pub, &p::adb())
}

// ---------------------------------------------------------------------------
// Offers (§6)
// ---------------------------------------------------------------------------

/// STREAM encryption of a file (format-v1.md §6) with the offer chunk AAD.
pub fn stream_seal(fk: &[u8; 32], prefix: &[u8; 19], aad: &[u8], pt: &[u8]) -> Vec<u8> {
    let n = pt.len().div_ceil(65_536).max(1);
    let mut out = Vec::new();
    for i in 0..n {
        let chunk = &pt[(i * 65_536).min(pt.len())..((i + 1) * 65_536).min(pt.len())];
        let mut nonce = [0u8; 24];
        nonce[..19].copy_from_slice(prefix);
        nonce[19..23].copy_from_slice(&(i as u32).to_be_bytes());
        nonce[23] = u8::from(i == n - 1);
        out.extend(xc_seal(fk, &nonce, aad, chunk));
    }
    out
}

pub fn stream_open(
    fk: &[u8; 32],
    prefix: &[u8; 19],
    aad: &[u8],
    blob: &[u8],
) -> Result<Vec<u8>, &'static str> {
    if blob.is_empty() {
        return Err("stream_truncated");
    }
    let pieces: Vec<&[u8]> = blob.chunks(65_552).collect();
    let mut out = Vec::new();
    for (i, c) in pieces.iter().enumerate() {
        let mut nonce = [0u8; 24];
        nonce[..19].copy_from_slice(prefix);
        nonce[19..23].copy_from_slice(&(i as u32).to_be_bytes());
        nonce[23] = u8::from(i == pieces.len() - 1);
        out.extend(xc_open(fk, &nonce, aad, c).ok_or("decryption_failed")?);
    }
    Ok(out)
}

pub fn chunk_aad(offer_id: &str, index: u32) -> Vec<u8> {
    let mut v = label("tomi/offer/v1/aad/chunk");
    v.extend(OFFER_FORMAT.to_be_bytes());
    v.extend(uuid16(offer_id));
    v.extend(index.to_be_bytes());
    v
}

pub fn pad(plain: &[u8]) -> Vec<u8> {
    let mut v = plain.to_vec();
    v.push(0x80);
    while !v.len().is_multiple_of(256) {
        v.push(0);
    }
    v
}

pub fn unpad(padded: &[u8]) -> Option<Vec<u8>> {
    if padded.is_empty() || !padded.len().is_multiple_of(256) {
        return None;
    }
    let end = padded.iter().rposition(|b| *b != 0)?;
    if padded[end] != 0x80 || padded.len() - 1 - end > 255 {
        return None;
    }
    Some(padded[..end].to_vec())
}

#[derive(Clone)]
pub struct FileIn {
    pub blob_id: String,
    pub name: String,
    pub content: Vec<u8>,
    pub fk: [u8; 32],
    pub prefix: [u8; 19],
}

#[derive(Clone)]
pub struct OfferIn {
    pub offer_id: String,
    pub sender_space: String,
    pub recipient_space: String,
    pub sender: Device,
    pub sender_anchor: [u8; 32],
    pub recipient_anchor: [u8; 32],
    pub recipients: Vec<Device>,
    pub created_at: u64,
    pub files: Vec<FileIn>,
    pub keep_secs: Option<u64>,
    /// A raw manifest (negative vectors); the signature then covers this text.
    pub manifest_override: Option<String>,
    pub ck: [u8; 32],
    pub eph: Vec<[u8; 32]>,
    pub nonces: Vec<[u8; 24]>,
    pub payload_nonce: [u8; 24],
}

pub struct OfferOut {
    pub envelope: Vec<u8>,
    pub blobs: Vec<Vec<u8>>,
    pub blob_sizes: Vec<u64>,
    pub manifest: String,
    pub offer_hash: [u8; 32],
    pub tbs: Vec<u8>,
    pub signature: Vec<u8>,
    pub plain: Vec<u8>,
    pub padded: Vec<u8>,
    pub sealed: Vec<([u8; 32], Vec<u8>)>,
}

pub fn manifest_json(files: &[FileIn], keep_secs: Option<u64>) -> String {
    let fs: Vec<Value> = files
        .iter()
        .map(|f| {
            json!({
                "blob_id": f.blob_id, "name": f.name, "size": f.content.len(),
                "key": B64.encode(f.fk), "nonce_prefix": B64.encode(f.prefix),
            })
        })
        .collect();
    let mut m = json!({ "files": fs });
    if let Some(k) = keep_secs {
        m["keep_secs"] = json!(k);
    }
    m.to_string()
}

pub fn offer_hash(manifest: &str) -> [u8; 32] {
    sha256(&[b"tomi/offer/v1/hash", &[0], manifest.as_bytes()])
}

#[allow(clippy::too_many_arguments)]
pub fn offer_tbs(
    sender_space: &[u8; 16],
    recipient_space: &[u8; 16],
    sender_anchor: &[u8; 32],
    recipient_anchor: &[u8; 32],
    offer_id: &[u8; 16],
    sender_ed: &[u8; 32],
    created_at: u64,
    hash: &[u8; 32],
    blobs: &[([u8; 16], u64)],
) -> Vec<u8> {
    let mut t = label("tomi/offer/v1/sig/offer");
    t.extend(OFFER_FORMAT.to_be_bytes());
    t.extend(sender_space);
    t.extend(recipient_space);
    t.extend(sender_anchor);
    t.extend(recipient_anchor);
    t.extend(offer_id);
    t.extend(sender_ed);
    t.extend(created_at.to_be_bytes());
    t.extend(hash);
    t.extend((blobs.len() as u32).to_be_bytes());
    for (id, size) in blobs {
        t.extend(id);
        t.extend(size.to_be_bytes());
    }
    t
}

fn transport_aad(
    sender_space: &[u8; 16],
    recipient_space: &[u8; 16],
    offer_id: &[u8; 16],
    r_ed: &[u8; 32],
) -> Vec<u8> {
    let mut a = label("tomi/offer/v1/aad/key-transport");
    a.extend(sender_space);
    a.extend(recipient_space);
    a.extend(offer_id);
    a.extend(r_ed);
    a
}

fn transport_key(shared: &[u8; 32], e_pub: &[u8; 32], r_x: &[u8; 32]) -> [u8; 32] {
    let mut salt = e_pub.to_vec();
    salt.extend(r_x);
    let mut k = [0u8; 32];
    Hkdf::<Sha256>::new(Some(&salt), shared)
        .expand(b"tomi/offer/v1/hkdf/key-transport", &mut k)
        .expect("hkdf");
    k
}

fn payload_aad(
    offer_id: &[u8; 16],
    sender_space: &[u8; 16],
    recipient_space: &[u8; 16],
) -> Vec<u8> {
    let mut a = label("tomi/offer/v1/aad/payload");
    a.extend(OFFER_FORMAT.to_be_bytes());
    a.extend(offer_id);
    a.extend(sender_space);
    a.extend(recipient_space);
    a
}

pub fn build_offer(i: &OfferIn) -> OfferOut {
    let (oid, ss, rs) = (
        uuid16(&i.offer_id),
        uuid16(&i.sender_space),
        uuid16(&i.recipient_space),
    );
    let blobs: Vec<Vec<u8>> = i
        .files
        .iter()
        .enumerate()
        .map(|(n, f)| {
            stream_seal(
                &f.fk,
                &f.prefix,
                &chunk_aad(&i.offer_id, n as u32),
                &f.content,
            )
        })
        .collect();
    let blob_sizes: Vec<u64> = blobs.iter().map(|b| b.len() as u64).collect();
    let manifest = i
        .manifest_override
        .clone()
        .unwrap_or_else(|| manifest_json(&i.files, i.keep_secs));
    let hash = offer_hash(&manifest);
    let list: Vec<([u8; 16], u64)> = i
        .files
        .iter()
        .zip(&blob_sizes)
        .map(|(f, s)| (uuid16(&f.blob_id), *s))
        .collect();
    let tbs = offer_tbs(
        &ss,
        &rs,
        &i.sender_anchor,
        &i.recipient_anchor,
        &oid,
        &i.sender.ed_pk,
        i.created_at,
        &hash,
        &list,
    );
    let signature = i.sender.sign(&tbs);
    let mut plain = i.sender.ed_pk.to_vec();
    plain.extend(i.created_at.to_be_bytes());
    plain.extend(&signature);
    plain.extend(manifest.as_bytes());
    let padded = pad(&plain);

    let mut rec: Vec<(usize, &Device)> = i.recipients.iter().enumerate().collect();
    rec.sort_by_key(|a| a.1.ed_pk);
    let mut sealed = Vec::new();
    for (idx, d) in rec {
        let eph = x25519_dalek::StaticSecret::from(i.eph[idx]);
        let e_pub = x25519_dalek::PublicKey::from(&eph).to_bytes();
        let shared = eph
            .diffie_hellman(&x25519_dalek::PublicKey::from(d.x_pk))
            .to_bytes();
        let k = transport_key(&shared, &e_pub, &d.x_pk);
        let mut s = e_pub.to_vec();
        s.extend(i.nonces[idx]);
        s.extend(xc_seal(
            &k,
            &i.nonces[idx],
            &transport_aad(&ss, &rs, &oid, &d.ed_pk),
            &i.ck,
        ));
        sealed.push((d.ed_pk, s));
    }
    let mut env = b"TOFR".to_vec();
    env.extend(OFFER_FORMAT.to_be_bytes());
    env.extend(oid);
    env.extend(ss);
    env.extend(rs);
    env.push(sealed.len() as u8);
    for (ed, s) in &sealed {
        env.extend(ed);
        env.extend(s);
    }
    env.extend(i.payload_nonce);
    env.extend(xc_seal(
        &i.ck,
        &i.payload_nonce,
        &payload_aad(&oid, &ss, &rs),
        &padded,
    ));
    OfferOut {
        envelope: env,
        blobs,
        blob_sizes,
        manifest,
        offer_hash: hash,
        tbs,
        signature,
        plain,
        padded,
        sealed,
    }
}

// --- manifest reader (§6.6) ---

struct Check;
impl<'de> Deserialize<'de> for Check {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Check;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("any json")
            }
            fn visit_bool<E>(self, _: bool) -> Result<Check, E> {
                Ok(Check)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Check, E> {
                Ok(Check)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Check, E> {
                Ok(Check)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Check, E> {
                Ok(Check)
            }
            fn visit_str<E>(self, _: &str) -> Result<Check, E> {
                Ok(Check)
            }
            fn visit_unit<E>(self) -> Result<Check, E> {
                Ok(Check)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Check, A::Error> {
                while a.next_element::<Check>()?.is_some() {}
                Ok(Check)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Check, A::Error> {
                let mut seen = BTreeSet::new();
                while let Some(k) = a.next_key::<String>()? {
                    if !seen.insert(k) {
                        return Err(serde::de::Error::custom("duplicate key"));
                    }
                    a.next_value::<Check>()?;
                }
                Ok(Check)
            }
        }
        d.deserialize_any(V)
    }
}

#[derive(Clone, Debug)]
pub struct ManifestFile {
    pub blob_id: [u8; 16],
    pub blob_id_text: String,
    pub name: String,
    pub size: u64,
    pub fk: [u8; 32],
    pub prefix: [u8; 19],
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub files: Vec<ManifestFile>,
    pub keep_secs: Option<u64>,
}

fn b64_canonical<const N: usize>(v: &Value) -> Option<[u8; N]> {
    let s = v.as_str()?;
    let b = B64.decode(s).ok()?;
    if B64.encode(&b) != s {
        return None;
    }
    <[u8; N]>::try_from(b.as_slice()).ok()
}

/// Reads a manifest through the allowlist: only known fields are read, unknown ones are ignored.
pub fn read_manifest(text: &[u8]) -> Result<Manifest, &'static str> {
    let s = std::str::from_utf8(text).map_err(|_| "offer_malformed")?;
    serde_json::from_str::<Check>(s).map_err(|_| "offer_malformed")?;
    let v: Value = serde_json::from_str(s).map_err(|_| "offer_malformed")?;
    let root = v.as_object().ok_or("offer_malformed")?;
    match root.get("secret") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => {}
        Some(_) => return Err("offer_secret_refused"),
    }
    let files = root
        .get("files")
        .and_then(Value::as_array)
        .ok_or("offer_malformed")?;
    if !(1..=32).contains(&files.len()) {
        return Err("offer_malformed");
    }
    let mut out = Vec::new();
    let mut total = 0u64;
    let mut ids = BTreeSet::new();
    for f in files {
        let o = f.as_object().ok_or("offer_malformed")?;
        let id_text = o
            .get("blob_id")
            .and_then(Value::as_str)
            .ok_or("offer_malformed")?;
        let id = uuid::Uuid::parse_str(id_text).map_err(|_| "offer_malformed")?;
        if id.hyphenated().to_string() != id_text || !ids.insert(*id.as_bytes()) {
            return Err("offer_malformed");
        }
        let name = o
            .get("name")
            .and_then(Value::as_str)
            .ok_or("offer_malformed")?;
        if name.is_empty() || name.len() > 255 {
            return Err("offer_malformed");
        }
        let size = o
            .get("size")
            .and_then(Value::as_u64)
            .ok_or("offer_malformed")?;
        if size > MAX_FILE {
            return Err("offer_malformed");
        }
        total += size;
        let fk = o
            .get("key")
            .and_then(b64_canonical::<32>)
            .ok_or("offer_malformed")?;
        let prefix = o
            .get("nonce_prefix")
            .and_then(b64_canonical::<19>)
            .ok_or("offer_malformed")?;
        out.push(ManifestFile {
            blob_id: *id.as_bytes(),
            blob_id_text: id_text.to_string(),
            name: name.to_string(),
            size,
            fk,
            prefix,
        });
    }
    if total > MAX_OFFER_BYTES {
        return Err("offer_malformed");
    }
    let keep_secs = match root.get("keep_secs") {
        None | Some(Value::Null) => None,
        Some(k) => match k.as_u64() {
            Some(n) if (1..=2_592_000).contains(&n) => Some(n),
            _ => return Err("offer_malformed"),
        },
    };
    Ok(Manifest {
        files: out,
        keep_secs,
    })
}

/// What the manifest of a hidden offer (§7.6) says once its names are read: the files, then the
/// message as one more entry without a name, in the order of the signed blob list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HiddenShape {
    pub hidden: bool,
    pub has_message: bool,
}

/// The manifest a sender of a hidden offer writes (§6.6): `files` empty, `hidden_files` after it,
/// `hidden_message` after `keep_secs`. `message` is the blob of the padded message.
pub fn hidden_manifest_json(
    files: &[FileIn],
    message: Option<&FileIn>,
    keep_secs: Option<u64>,
) -> String {
    let mut s = String::from("{\"files\":[]");
    if !files.is_empty() {
        let list: Value = serde_json::from_str(&manifest_json(files, None)).expect("json");
        s.push_str(&format!(",\"hidden_files\":{}", list["files"]));
    }
    if let Some(k) = keep_secs {
        s.push_str(&format!(",\"keep_secs\":{k}"));
    }
    if let Some(m) = message {
        s.push_str(&format!(",\"hidden_message\":{}", message_ref(m)));
    }
    s.push('}');
    s
}

/// The object that names the blob of a message (§6.6).
pub fn message_ref(m: &FileIn) -> Value {
    json!({
        "blob_id": m.blob_id, "key": B64.encode(m.fk), "nonce_prefix": B64.encode(m.prefix),
        "size": m.content.len(),
    })
}

/// The reader of §6.6 **with** `hidden_files` and `hidden_message`. [`read_manifest`] is the reader
/// without them, that is an app older than them. An ordinary `message` is outside this reference: it is
/// only looked for beside a hidden field.
pub fn read_manifest_hidden(text: &[u8]) -> Result<(Manifest, HiddenShape), &'static str> {
    const BAD: &str = "offer_malformed";
    let s = std::str::from_utf8(text).map_err(|_| BAD)?;
    serde_json::from_str::<Check>(s).map_err(|_| BAD)?;
    let v: Value = serde_json::from_str(s).map_err(|_| BAD)?;
    let root = v.as_object().ok_or(BAD)?;
    match root.get("secret") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => {}
        Some(_) => return Err("offer_secret_refused"),
    }
    let hidden_files = match root.get("hidden_files") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err(BAD),
    };
    let message = match root.get("hidden_message") {
        None | Some(Value::Null) => None,
        Some(Value::Object(o)) => Some(o),
        Some(_) => return Err(BAD),
    };
    if hidden_files.is_empty() && message.is_none() {
        let shape = HiddenShape {
            hidden: false,
            has_message: false,
        };
        return read_manifest(text).map(|m| (m, shape));
    }
    if root.get("files").and_then(Value::as_array).map(Vec::len) != Some(0)
        || root.get("message").is_some_and(|m| !m.is_null())
    {
        return Err(BAD);
    }
    // The entries and the blob of the message follow the rules of any file: same reader.
    let mut entries = hidden_files;
    if entries.len() > 32 {
        return Err(BAD);
    }
    let mut out = Manifest {
        files: Vec::new(),
        keep_secs: None,
    };
    let mut total_ids = BTreeSet::new();
    if !entries.is_empty() {
        let files = std::mem::take(&mut entries);
        out = read_manifest(json!({ "files": files }).to_string().as_bytes())?;
        total_ids.extend(out.files.iter().map(|f| f.blob_id));
    }
    if let Some(m) = message {
        let mut one = Value::Object(m.clone());
        one["name"] = json!("message");
        let size = m.get("size").and_then(Value::as_u64).ok_or(BAD)?;
        if size % 256 != 0 || !(256..=1_048_576).contains(&size) {
            return Err(BAD);
        }
        let mut read = read_manifest(json!({ "files": [one] }).to_string().as_bytes())?;
        let mut entry = read.files.remove(0);
        entry.name = String::new();
        if !total_ids.insert(entry.blob_id) {
            return Err(BAD);
        }
        out.files.push(entry);
    }
    out.keep_secs = match root.get("keep_secs") {
        None | Some(Value::Null) => None,
        Some(k) => match k.as_u64() {
            Some(n) if (1..=2_592_000).contains(&n) => Some(n),
            _ => return Err(BAD),
        },
    };
    let shape = HiddenShape {
        hidden: true,
        has_message: message.is_some(),
    };
    Ok((out, shape))
}

/// The message of an offer, from its padded blob: title, text and link, nothing else (§6.6). Only what
/// the vectors need: the sanitising of §7.1 is covered by `names.json` and the tests of the core.
pub fn read_message(padded: &[u8]) -> Result<Value, &'static str> {
    const BAD: &str = "offer_malformed";
    let json = unpad(padded).ok_or(BAD)?;
    serde_json::from_slice::<Check>(&json).map_err(|_| BAD)?;
    let v: Value = serde_json::from_slice(&json).map_err(|_| BAD)?;
    let root = v.as_object().ok_or(BAD)?;
    let mut out = json!({});
    for k in ["title", "url"] {
        if let Some(Value::String(t)) = root.get(k) {
            out[k] = json!(t);
        }
    }
    if let Some(Value::Object(t)) = root.get("text") {
        let plain = t.get("plain").and_then(Value::as_str).ok_or(BAD)?;
        let md = t.get("markdown").and_then(Value::as_str);
        let shown = md.is_some() && t.get("source_format") == Some(&json!("markdown"));
        out["text"] = json!({
            "plain": plain,
            "source_format": if shown { "markdown" } else { "plain" },
        });
        if let Some(md) = md {
            out["text"]["markdown"] = json!(md);
        }
    }
    Ok(out)
}

#[derive(Clone)]
pub struct LinkView {
    pub sender_space: [u8; 16],
    pub recipient_space: [u8; 16],
    /// The sender's anchor, as pinned by the recipient.
    pub sender_anchor: [u8; 32],
    /// The recipient's own anchor, as the sender pinned it (and the recipient's link record states).
    pub recipient_anchor: [u8; 32],
    pub accepted_senders: Vec<[u8; 32]>,
}

#[derive(Debug)]
pub struct Opened {
    pub offer_id: [u8; 16],
    pub sender_ed: [u8; 32],
    pub created_at: u64,
    pub manifest: Manifest,
    pub manifest_text: String,
}

/// §6.7, in order. `relay_blob_sizes` are the sizes the relay reports for the blobs, in order.
pub fn open_offer(
    env: &[u8],
    relay_blob_sizes: &[u64],
    link: &LinkView,
    me: &Device,
    now_ms: u64,
    ledger: &[[u8; 16]],
) -> Result<Opened, &'static str> {
    open_offer_by(
        read_manifest,
        env,
        relay_blob_sizes,
        link,
        me,
        now_ms,
        ledger,
    )
}

/// [`open_offer`] as read by an app that knows the hidden offer (§7.6). In `Opened.manifest` the message
/// is the last entry.
pub fn open_offer_hidden(
    env: &[u8],
    relay_blob_sizes: &[u64],
    link: &LinkView,
    me: &Device,
    now_ms: u64,
    ledger: &[[u8; 16]],
) -> Result<(Opened, HiddenShape), &'static str> {
    let opened = open_offer_by(
        |t| read_manifest_hidden(t).map(|(m, _)| m),
        env,
        relay_blob_sizes,
        link,
        me,
        now_ms,
        ledger,
    )?;
    let (_, shape) = read_manifest_hidden(opened.manifest_text.as_bytes())?;
    Ok((opened, shape))
}

fn open_offer_by(
    read: fn(&[u8]) -> Result<Manifest, &'static str>,
    env: &[u8],
    relay_blob_sizes: &[u64],
    link: &LinkView,
    me: &Device,
    now_ms: u64,
    ledger: &[[u8; 16]],
) -> Result<Opened, &'static str> {
    // 1
    if env.len() > OFFER_ENVELOPE_MAX || env.len() < 57 || &env[..4] != b"TOFR" {
        return Err("offer_malformed");
    }
    if u32::from_be_bytes(arr(&env[4..8])) != OFFER_FORMAT {
        return Err("offer_unsupported");
    }
    let oid: [u8; 16] = arr(&env[8..24]);
    let ss: [u8; 16] = arr(&env[24..40]);
    let rs: [u8; 16] = arr(&env[40..56]);
    if ss != link.sender_space || rs != link.recipient_space {
        return Err("offer_not_for_link");
    }
    // 2
    let n = env[56] as usize;
    if !(1..=MAX_RECIPIENTS).contains(&n) || env.len() < 57 + 136 * n + 24 + 16 {
        return Err("offer_malformed");
    }
    let recs: Vec<(&[u8], &[u8])> = (0..n)
        .map(|k| {
            (
                &env[57 + 136 * k..57 + 136 * k + 32],
                &env[57 + 136 * k + 32..57 + 136 * (k + 1)],
            )
        })
        .collect();
    if !recs.windows(2).all(|w| w[0].0 < w[1].0) {
        return Err("offer_malformed");
    }
    let mine = recs
        .iter()
        .find(|(ed, _)| *ed == me.ed_pk)
        .ok_or("offer_not_for_me")?;
    // 3
    let sealed = mine.1;
    let e_pub: [u8; 32] = arr(&sealed[..32]);
    let nonce: [u8; 24] = arr(&sealed[32..56]);
    let shared = x25519_dalek::StaticSecret::from(me.x_secret)
        .diffie_hellman(&x25519_dalek::PublicKey::from(e_pub))
        .to_bytes();
    if shared == [0u8; 32] {
        return Err("offer_decryption_failed");
    }
    let k = transport_key(&shared, &e_pub, &me.x_pk);
    let ck = xc_open(
        &k,
        &nonce,
        &transport_aad(&ss, &rs, &oid, &me.ed_pk),
        &sealed[56..],
    )
    .ok_or("offer_decryption_failed")?;
    let ck: [u8; 32] = arr(&ck);
    let po = 57 + 136 * n;
    let pnonce: [u8; 24] = arr(&env[po..po + 24]);
    let padded = xc_open(&ck, &pnonce, &payload_aad(&oid, &ss, &rs), &env[po + 24..])
        .ok_or("offer_decryption_failed")?;
    if padded.len() > MANIFEST_PADDED_MAX {
        return Err("offer_malformed");
    }
    let plain = unpad(&padded).ok_or("offer_malformed")?;
    // 4
    if plain.len() < 32 + 8 + 64 + 2 {
        return Err("offer_malformed");
    }
    let sender_ed: [u8; 32] = arr(&plain[..32]);
    let created_at = u64::from_be_bytes(arr(&plain[32..40]));
    let sig = &plain[40..104];
    let manifest_bytes = &plain[104..];
    let manifest = read(manifest_bytes)?;
    if relay_blob_sizes.len() != manifest.files.len() {
        return Err("offer_blob_mismatch");
    }
    for (f, size) in manifest.files.iter().zip(relay_blob_sizes) {
        if *size != f.size + 16 * f.size.div_ceil(65_536).max(1) {
            return Err("offer_blob_mismatch");
        }
    }
    // 5
    if created_at > now_ms + 3_600_000 || created_at + OFFER_TTL_MS + DAY_MS < now_ms {
        return Err("offer_stale");
    }
    if ledger.contains(&oid) {
        return Err("offer_replayed");
    }
    // 6
    if !link.accepted_senders.contains(&sender_ed) {
        return Err("offer_sender_unknown");
    }
    let list: Vec<([u8; 16], u64)> = manifest
        .files
        .iter()
        .zip(relay_blob_sizes)
        .map(|(f, s)| (f.blob_id, *s))
        .collect();
    let hash = sha256(&[b"tomi/offer/v1/hash", &[0], manifest_bytes]);
    let tbs = offer_tbs(
        &ss,
        &rs,
        &link.sender_anchor,
        &link.recipient_anchor,
        &oid,
        &sender_ed,
        created_at,
        &hash,
        &list,
    );
    if !verify(&sender_ed, &tbs, sig) {
        return Err("offer_signature_invalid");
    }
    Ok(Opened {
        offer_id: oid,
        sender_ed,
        created_at,
        manifest,
        manifest_text: String::from_utf8_lossy(manifest_bytes).into_owned(),
    })
}

// ---------------------------------------------------------------------------
// Names and the allowlist (§7.1, §7.4)
// ---------------------------------------------------------------------------

fn is_format_char(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x061C | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F
        | 0xFEFF | 0xFFF9..=0xFFFB)
}

pub fn sanitize_name(raw: &str) -> String {
    let mut s = String::new();
    let mut space = false;
    for c in raw.chars() {
        if c.is_control() && !c.is_whitespace()
            || is_format_char(c)
            || matches!(c, '/' | '\\' | ':')
        {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            space = true;
            continue;
        }
        if space && !s.is_empty() {
            s.push(' ');
        }
        space = false;
        s.push(c);
    }
    let mut s = s.trim_matches([' ', '.']).to_string();
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        s.insert(0, '_');
    }
    if s.len() > 255 {
        let ext = s
            .rfind('.')
            .filter(|i| s.len() - i <= 16)
            .map(|i| s[i..].to_string())
            .unwrap_or_default();
        let base = &s[..s.len() - ext.len()];
        let mut cut = 255 - ext.len();
        while !base.is_char_boundary(cut) {
            cut -= 1;
        }
        s = format!("{}{}", base[..cut].trim_end_matches([' ', '.']), ext);
    }
    if s.is_empty() {
        "file".to_string()
    } else {
        s
    }
}

pub fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("txt") => "text/plain",
        Some("md") => "text/markdown",
        Some("csv") => "text/csv",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "video/mp4",
        _ => "application/octet-stream",
    }
}

pub struct Local<'a> {
    pub new_item_id: &'a str,
    pub device_id: &'a str,
    pub now_ms: u64,
    pub new_blob_ids: Vec<&'a str>,
    pub new_keys: Vec<[u8; 32]>,
    pub new_prefixes: Vec<[u8; 19]>,
    pub petname: &'a str,
    pub level: &'a str,
    pub space_id: &'a str,
    pub offer_id: &'a str,
    pub apply_keep: bool,
}

/// The recipient's item payload, built **only** from the allowlist (§7.4).
pub fn project(o: &Opened, l: &Local) -> Value {
    let atts: Vec<Value> = o
        .manifest
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let name = sanitize_name(&f.name);
            json!({
                "blob_id": l.new_blob_ids[i], "mime": mime_for(&name), "name": name, "size": f.size,
                "key": B64.encode(l.new_keys[i]), "nonce_prefix": B64.encode(l.new_prefixes[i]),
            })
        })
        .collect();
    let mut item = json!({
        "id": l.new_item_id, "source_device": l.device_id, "created_at": l.now_ms,
        "attachments": atts,
        "provenance": { "kind": "contact", "space_id": l.space_id, "offer_id": l.offer_id,
                        "name": l.petname, "level": l.level, "at": l.now_ms },
    });
    if let (true, Some(k)) = (l.apply_keep, o.manifest.keep_secs) {
        item["expires_at"] = json!(l.now_ms + k * 1000);
    }
    item
}

/// The item of a hidden offer (§7.6): the allowlist of §7.4, the message, and `secret`. `message` is the
/// padded plaintext of its blob.
pub fn project_hidden(
    o: &Opened,
    shape: HiddenShape,
    message: Option<&[u8]>,
    l: &Local,
) -> Result<Value, &'static str> {
    let mut files_only = Opened {
        offer_id: o.offer_id,
        sender_ed: o.sender_ed,
        created_at: o.created_at,
        manifest: o.manifest.clone(),
        manifest_text: o.manifest_text.clone(),
    };
    if shape.has_message {
        files_only.manifest.files.pop();
    }
    let mut item = project(&files_only, l);
    if let Some(m) = message {
        for (k, v) in read_message(m)?.as_object().expect("object") {
            item[k] = v.clone();
        }
    }
    if shape.hidden {
        item["secret"] = json!(true);
    }
    Ok(item)
}

// ---------------------------------------------------------------------------
// Synchronised records (§5)
// ---------------------------------------------------------------------------

pub struct LinkRecord<'a> {
    pub own_space: &'a str,
    pub peer_space: &'a str,
    pub at_ms: u64,
    /// Raised by every exchange; a `removed` statement dominates `active` of the same generation.
    pub generation: u32,
    pub state: u8,
    pub level: u8,
    pub flags: u8,
    pub peer_anchor: [u8; 32],
    pub own_anchor: [u8; 32],
    pub accepted_n: u64,
    pub devices: Vec<([u8; 32], u8)>,
    pub petname: &'a str,
    pub presented: &'a str,
}

pub fn link_statement(signer: &Device, r: &LinkRecord) -> Vec<u8> {
    let mut t = label("tomi/contact/v1/sig/link");
    t.extend(uuid16(r.own_space));
    t.extend(uuid16(r.peer_space));
    t.extend(r.at_ms.to_be_bytes());
    t.extend(r.generation.to_be_bytes());
    t.extend([r.state, r.level, r.flags]);
    t.extend(signer.ed_pk);
    t.extend(r.peer_anchor);
    t.extend(r.own_anchor);
    t.extend(r.accepted_n.to_be_bytes());
    t.push(r.devices.len() as u8);
    for (ed, c) in &r.devices {
        t.extend(ed);
        t.push(*c);
    }
    t.push(r.petname.len() as u8);
    t.extend(r.petname.as_bytes());
    t.push(r.presented.len() as u8);
    t.extend(r.presented.as_bytes());
    signed(signer, t)
}

#[allow(clippy::too_many_arguments)]
pub fn outgoing_statement(
    signer: &Device,
    own_space: &str,
    peer_space: &str,
    offer_id: &str,
    at_ms: u64,
    created_at: u64,
    state: u8,
    n_files: u16,
    total: u64,
    first_name: &str,
) -> Vec<u8> {
    let mut t = label("tomi/contact/v1/sig/outgoing-offer");
    t.extend(uuid16(own_space));
    t.extend(uuid16(peer_space));
    t.extend(uuid16(offer_id));
    t.extend(at_ms.to_be_bytes());
    t.extend(created_at.to_be_bytes());
    t.push(state);
    t.extend(n_files.to_be_bytes());
    t.extend(total.to_be_bytes());
    t.extend(signer.ed_pk);
    t.push(first_name.len() as u8);
    t.extend(first_name.as_bytes());
    signed(signer, t)
}

// ---------------------------------------------------------------------------
// Fixtures shared by the generator and the test
// ---------------------------------------------------------------------------

pub const ALEX_SPACE: &str = "5e1f0c2a-7b3d-4e8f-9a61-0c2d4e6f8a10";
pub const LEA_SPACE: &str = "9c4b7a10-2d3e-4f5a-8b6c-7d8e9f0a1b2c";

/// Alex: devices A1 (anchor), A2, A3. Léa: devices L1 (anchor), L2, L3.
pub fn alex() -> [Device; 3] {
    [p::device_a(), p::device_c(), Device::new("A3", 0x50, 0x90)]
}
pub fn lea() -> [Device; 3] {
    [
        p::device_b(),
        Device::new("L2", 0x40, 0x80),
        Device::new("L3", 0x60, 0xa0),
    ]
}

pub fn exchange_inputs() -> Exchange {
    Exchange {
        relay_authority: "relay.example.org".into(),
        channel_id: "4821".into(),
        ranks: [465, 1633],
        sid: arr(&seq(0, 16)),
        ya: arr(&unhex(
            "da3d23700a9e5699258aef94dc060dfda5ebb61f02a5ea77fad53f4ff0976d08",
        )),
        yb: arr(&unhex(
            "d2316b454718c35362d83d69df6320f38578ed5984651435e2949762d900b80d",
        )),
    }
}

pub const T0: u64 = 1_793_750_000_000;

pub fn hexs(v: &[u8]) -> String {
    h(v)
}

/// `OfferOutcome` (§5.3): what this person did with an offer, for their other devices' ledgers.
pub fn outcome_statement(
    signer: &Device,
    own_space: &str,
    peer_space: &str,
    offer_id: &str,
    at_ms: u64,
    outcome: u8,
) -> Vec<u8> {
    let mut t = label("tomi/contact/v1/sig/offer-outcome");
    t.extend(uuid16(own_space));
    t.extend(uuid16(peer_space));
    t.extend(uuid16(offer_id));
    t.extend(at_ms.to_be_bytes());
    t.push(outcome);
    t.extend(signer.ed_pk);
    signed(signer, t)
}
