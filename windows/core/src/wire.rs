//! P2P datagram and command framing (Kotlin `P2PWire.kt`, SDK `p2p/codec.js`). Pure functions.
//!
//! Datagram: `[0xF1, type][len u16 BE][payload]`. A DATA payload is `[0xD1, dataType][seq u16 BE]` then one or more
//! frames `"XZYH"[cmd u16 LE][len u32 LE][version][?][channel][signCode][type][?]` + body (16-byte frame header).
//! Outbound command bodies are `[len u16 LE][0 0][magic 2][channel][signCode][streamId][0]` + data.

use crate::bytes::{u16le, u32le};
use crate::crypto;

pub(crate) const MAGIC: &[u8; 4] = b"XZYH";

// Request message types
pub(crate) const LOCAL_LOOKUP: [u8; 2] = [0xF1, 0x30];
pub(crate) const CHECK_CAM: [u8; 2] = [0xF1, 0x41];
/// "P2P ready": sent instead of CHECK_CAM to the LAN lookup answer's port it skips the HomeBase's ~270 ms NAT-punch
/// routine (research/homebase-capabilities.md §1).
pub(crate) const P2P_RDY: [u8; 2] = [0xF1, 0x42];
pub(crate) const PING: [u8; 2] = [0xF1, 0xE0];
pub(crate) const PONG: [u8; 2] = [0xF1, 0xE1];
pub(crate) const DATA: [u8; 2] = [0xF1, 0xD0];
pub(crate) const ACK: [u8; 2] = [0xF1, 0xD1];
pub(crate) const END: [u8; 2] = [0xF1, 0xF0];
pub(crate) const LOOKUP_WITH_KEY: [u8; 2] = [0xF1, 0x26];
pub(crate) const LOOKUP_WITH_KEY2: [u8; 2] = [0xF1, 0x6A];
pub(crate) const RLY_HELLO: [u8; 2] = [0xF1, 0x70];
pub(crate) const RLY_PORT: [u8; 2] = [0xF1, 0x72];
pub(crate) const RLY_REQ: [u8; 2] = [0xF1, 0x80];
pub(crate) const RLY_PKT: [u8; 2] = [0xF1, 0x83];

// Response message types (second byte)
pub(crate) const R_LOCAL_LOOKUP_RESP: u8 = 0x41;
pub(crate) const R_LOOKUP_ADDR: u8 = 0x40;
pub(crate) const R_CAM_ID: u8 = 0x42;
pub(crate) const R_PING: u8 = 0xE0;
pub(crate) const R_PONG: u8 = 0xE1;
pub(crate) const R_DATA: u8 = 0xD0;
pub(crate) const R_ACK: u8 = 0xD1;
pub(crate) const R_END: u8 = 0xF0;
pub(crate) const R_P2P_REQ_ACK: u8 = 0x21;
pub(crate) const R_LIST_REQ_ACK: u8 = 0x69;
pub(crate) const R_RLY_HELLO_ACK: u8 = 0x71;
pub(crate) const R_RLY_PORT_ACK: u8 = 0x73;
pub(crate) const R_RLY_REQ_ACK: u8 = 0x81;
pub(crate) const R_RLY_TO: u8 = 0x82;
pub(crate) const R_RLY_RDY: u8 = 0x84;
/// eufy's cloud lookup servers listen here.
pub(crate) const CLOUD_LOOKUP_PORT: u16 = 32100;

pub(crate) const DT_DATA: u8 = 0;
pub(crate) const DT_VIDEO: u8 = 1;
#[allow(dead_code)]
pub(crate) const DT_CONTROL: u8 = 2;
pub(crate) const DT_BINARY: u8 = 3;

pub(crate) const LOCAL_LOOKUP_PORT: u16 = 32108;
pub(crate) const FRAME_HEADER: usize = 16;

pub(crate) fn frame_message(ty: [u8; 2], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&ty);
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// The padded-string form the device id and paths use (zero-padded to a multiple of `chunk`, at least one).
pub(crate) fn string_with_length(s: &str, chunk: usize) -> Vec<u8> {
    let b = s.as_bytes();
    let size = if b.len() < chunk { chunk } else { b.len().div_ceil(chunk) * chunk };
    let mut v = b.to_vec();
    v.resize(size, 0);
    v
}

/// "ABCDEFG-123456-XYZAB" → [prefix pad 8][number u32 BE][suffix pad 8].
pub(crate) fn p2p_did_to_buffer(did: &str) -> [u8; 20] {
    let a: Vec<&str> = did.split('-').collect();
    let mut out = [0u8; 20];
    let p = string_with_length(a.first().copied().unwrap_or(""), 8);
    out[..8].copy_from_slice(&p[..8]);
    let n: u32 = a.get(1).and_then(|x| x.parse().ok()).unwrap_or(0);
    out[8..12].copy_from_slice(&n.to_be_bytes());
    let s = string_with_length(a.get(2).copied().unwrap_or(""), 8);
    out[12..20].copy_from_slice(&s[..8]);
    out
}

pub(crate) fn check_cam_payload(did: &str) -> Vec<u8> {
    let mut v = p2p_did_to_buffer(did).to_vec();
    v.extend_from_slice(&[0, 0, 0]);
    v
}

/// A 16-byte address record: `[2 u16 BE][port u16 LE][ip octets reversed][8 zero]`.
pub(crate) fn encode_address(host: std::net::Ipv4Addr, port: u16) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[1] = 2;
    out[2..4].copy_from_slice(&port.to_le_bytes());
    let o = host.octets();
    out[4] = o[3]; out[5] = o[2]; out[6] = o[1]; out[7] = o[0];
    out
}

/// An address record at `at` → (host, port).
pub(crate) fn read_address(b: &[u8], at: usize) -> (std::net::Ipv4Addr, u16) {
    (std::net::Ipv4Addr::new(b[at + 7], b[at + 6], b[at + 5], b[at + 4]), u16le(b, at + 2) as u16)
}

/// LOOKUP_WITH_KEY: our device id, our own (private) address, `02 05 01 05`, the DSK key, 4 zero bytes.
pub(crate) fn lookup_with_key_payload(did: &str, self_host: std::net::Ipv4Addr, self_port: u16, dsk_key: &str) -> Vec<u8> {
    let mut v = p2p_did_to_buffer(did).to_vec();
    v.extend_from_slice(&encode_address(self_host, self_port));
    v.extend_from_slice(&[2, 5, 1, 5]);
    v.extend_from_slice(dsk_key.as_bytes());
    v.extend_from_slice(&[0; 4]);
    v
}

/// LOOKUP_WITH_KEY2 / ListReq_DSK: the device id, the DSK key, 4 zero bytes.
pub(crate) fn lookup_with_key2_payload(did: &str, dsk_key: &str) -> Vec<u8> {
    let mut v = p2p_did_to_buffer(did).to_vec();
    v.extend_from_slice(dsk_key.as_bytes());
    v.extend_from_slice(&[0; 4]);
    v
}

pub(crate) fn relay_request_payload(did: &str, relay_host: std::net::Ipv4Addr, relay_port: u16, mark: u32) -> Vec<u8> {
    let mut v = p2p_did_to_buffer(did).to_vec();
    v.extend_from_slice(&encode_address(relay_host, relay_port));
    v.extend_from_slice(&mark.to_be_bytes());
    v
}

pub(crate) fn relay_packet_payload(handle: u32, did: &str) -> Vec<u8> {
    let mut v = handle.to_be_bytes().to_vec();
    v.extend_from_slice(&p2p_did_to_buffer(did));
    v.extend_from_slice(&[0; 4]);
    v
}

/// LIST_REQ_ACK: `[count][pad 3]` then `count` 16-byte address records.
pub(crate) fn parse_relay_list(b: &[u8]) -> Vec<(std::net::Ipv4Addr, u16)> {
    let len = b.len();
    let count = if len > 4 { b[4] as usize } else { 0 };
    let mut out = Vec::new();
    let mut i = 0;
    while i < count && 8 + 16 * (i + 1) <= len {
        let a = read_address(b, 8 + 16 * i);
        if !a.0.is_unspecified() { out.push(a); }
        i += 1;
    }
    out
}

/// The station's cloud lookup servers from its `app_conn` / `p2p_conn` field (SDK `decodeP2PCloudIPs`).
pub(crate) fn decode_cloud_ips(data: &str) -> Vec<std::net::Ipv4Addr> {
    let table = crate::bytes::unhex("4959433db5bf6da347534f6165e371e9677f02030badb3892b2f35c16b8b959711e5a70deff1050783fb9d3bc5c713171d1f2529d3df");
    let encoded = data.split(':').next().unwrap_or("").as_bytes();
    let mut out = vec![0u8; encoded.len() / 2];
    for i in 0..out.len() {
        let mut z: i32 = 57;
        for j in 0..i { z ^= out[j] as i32; }
        let x = encoded[i * 2 + 1] as i32 - 65;
        let y = (encoded[i * 2] as i32 - 65) * 16;
        out[i] = (z ^ table[i % table.len()] as i32 ^ (x + y)) as u8;
    }
    String::from_utf8_lossy(&out).split(',').filter_map(|s| s.trim().parse::<std::net::Ipv4Addr>().ok()).collect()
}

/// The level-1 (AES-128-ECB) key: the station serial's last 7 chars + 9 chars of the DID from its first '-'.
pub(crate) fn level1_key(station_sn: &str, did: &str) -> Vec<u8> {
    let i = did.find('-').unwrap_or(0);
    let sn_tail = &station_sn[station_sn.len().saturating_sub(7)..];
    let end = did.len().min(i + 9);
    format!("{sn_tail}{}", &did[i..end]).into_bytes()
}

pub(crate) fn command_header(seq: u16, command_type: u16, data_type: u8) -> [u8; 10] {
    let mut h = [0u8; 10];
    h[0] = 0xD1;
    h[1] = data_type;
    h[2..4].copy_from_slice(&seq.to_be_bytes());
    h[4..8].copy_from_slice(MAGIC);
    h[8..10].copy_from_slice(&command_type.to_le_bytes());
    h
}

pub(crate) fn raw_command_payload(data: &[u8], channel: u8, sign_code: u8, magic0: u8, magic1: u8, stream_id: u8) -> Vec<u8> {
    let mut out = vec![0u8; 10 + data.len()];
    out[0..2].copy_from_slice(&(data.len() as u16).to_le_bytes());
    out[4] = magic0;
    out[5] = magic1;
    out[6] = channel;
    out[7] = sign_code;
    out[8] = stream_id;
    out[10..].copy_from_slice(data);
    out
}

pub(crate) fn void_command_payload(channel: u8) -> Vec<u8> { vec![0, 0, 0, 0, 1, 0, channel, 0, 0, 0] }

/// A string payload, AES-128-ECB (level 1) when `key` is given.
pub(crate) fn string_command_payload(value: &str, channel: u8, key: Option<&[u8]>, enc_type: u8) -> Vec<u8> {
    match key {
        Some(k) => raw_command_payload(&crypto::aes_ecb(true, k, &crypto::zero_pad16(value.as_bytes())), channel, enc_type, 1, 0, 0),
        None => raw_command_payload(value.as_bytes(), channel, 0, 1, 0, 0),
    }
}

pub(crate) fn int_string_command_payload(value: i32, value_sub: i32, s: &str, channel: u8, key: Option<&[u8]>, enc_type: u8) -> Vec<u8> {
    let mut body = Vec::with_capacity(8 + 128);
    body.extend_from_slice(&(value_sub as u32).to_le_bytes());
    body.extend_from_slice(&(value as u32).to_le_bytes());
    if !s.is_empty() { body.extend_from_slice(&string_with_length(s, 128)); }
    match key {
        Some(k) => raw_command_payload(&crypto::aes_ecb(true, k, &crypto::zero_pad16(&body)), channel, enc_type, 1, 0, 0),
        None => raw_command_payload(&body, channel, 0, 1, 0, 0),
    }
}

pub(crate) fn string_pair_command_payload(a: &str, b: &str, channel: u8, key: Option<&[u8]>, enc_type: u8) -> Vec<u8> {
    let mut body = vec![0u8; 5];
    body.extend_from_slice(&string_with_length(a, 128));
    body.extend_from_slice(&string_with_length(b, 128));
    match key {
        Some(k) => raw_command_payload(&crypto::aes_ecb(true, k, &crypto::zero_pad16(&body)), channel, enc_type, 1, 0, 0),
        None => raw_command_payload(&body, channel, 0, 1, 0, 0),
    }
}

/// `[channel u32?][value u32][account_id → 128]` (SDK `buildDirectBinaryBody`).
pub(crate) fn direct_binary_body(value: i32, account_id: &str, channel: Option<i32>) -> Option<Vec<u8>> {
    if account_id.is_empty() { return None; }
    let off = if channel.is_some() { 4 } else { 0 };
    let mut body = vec![0u8; off + 4 + 128];
    if let Some(c) = channel { body[0..4].copy_from_slice(&(c as u32).to_le_bytes()); }
    body[off..off + 4].copy_from_slice(&(value as u32).to_le_bytes());
    let a: Vec<u8> = account_id.bytes().filter(|c| c.is_ascii()).take(128).collect();
    body[off + 4..off + 4 + a.len()].copy_from_slice(&a);
    Some(body)
}

/// The rename body (SDK `buildDeviceNameBody`, cmd 1217): `[u32 0][u8 channel][name ≤127 B → 128][account_id → 128]`.
pub(crate) fn device_name_body(channel: i32, name: &str, account_id: &str) -> Option<Vec<u8>> {
    if account_id.is_empty() { return None; }
    let mut body = vec![0u8; 5 + 128 + 128];
    body[4] = (channel & 0xff) as u8;
    let mut n = name.to_string();
    while n.len() > 127 { n.pop(); }
    body[5..5 + n.len()].copy_from_slice(n.as_bytes());
    let a: Vec<u8> = account_id.bytes().filter(|c| c.is_ascii()).take(128).collect();
    body[5 + 128..5 + 128 + a.len()].copy_from_slice(&a);
    Some(body)
}

pub(crate) fn ack_payload(data_type: u8, seq: u16) -> [u8; 6] {
    let s = seq.to_be_bytes();
    [0xD1, data_type, 0, 1, s[0], s[1]]
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameHeader { pub command_id: u16, pub bytes_to_read: usize, pub version: u8, pub channel: u8, pub sign_code: u8, #[allow(dead_code)] pub ty: u8 }

pub(crate) fn parse_frame_header(b: &[u8]) -> FrameHeader {
    FrameHeader {
        command_id: u16le(b, 4) as u16,
        bytes_to_read: u32le(b, 6) as usize,
        version: b[10],
        channel: b[12],
        sign_code: b[13],
        ty: b[14],
    }
}

pub(crate) fn is_frame_start(b: &[u8]) -> bool { b.len() >= 4 && &b[..4] == MAGIC }

/// True when the (short) bytes are a prefix of "XZYH": a frame header cut by the datagram boundary.
pub(crate) fn is_magic_prefix(b: &[u8]) -> bool { b.iter().take(4).zip(MAGIC.iter()).all(|(a, m)| a == m) }

/// Command ids used here (SDK `CommandType` / `P2P_ENVELOPE`).
pub(crate) mod cmd {
    pub const START_REALTIME_MEDIA: i32 = 1003;
    pub const STOP_REALTIME_MEDIA: i32 = 1004;
    pub const DOWNLOAD_VIDEO: u16 = 1024;
    /// CMD_DOWNLOAD_CANCEL: stops a clip download mid-transfer (measured: the last frame comes 35–42 ms later).
    pub const DOWNLOAD_CANCEL: u16 = 1051;
    pub const GATEWAYINFO: u16 = 1100;
    pub const CAMERA_INFO: u16 = 1103;
    pub const GET_DEVICE_PING: u16 = 1152;
    pub const VIDEO_FRAME: u16 = 1300;
    pub const AUDIO_FRAME: u16 = 1301;
    pub const DOWNLOAD_FINISH: u16 = 1304;
    pub const DATABASE: i32 = 1306;
    pub const DATABASE_IMAGE: u16 = 1308;
    pub const SET_PAYLOAD: u16 = 1350;
    pub const CONTROL_PAYLOAD: u16 = 1700;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn did_buffer() {
        let b = p2p_did_to_buffer("ABCDEFG-123456-XYZAB");
        assert_eq!(&b[..7], b"ABCDEFG");
        assert_eq!(&b[8..12], &123456u32.to_be_bytes());
        assert_eq!(&b[12..17], b"XYZAB");
        assert_eq!(check_cam_payload("A-1-B").len(), 23);
    }

    #[test]
    fn level1() {
        assert_eq!(level1_key("T8030P1322512ABC", "ABCDEFG-123456-XYZAB"), b"22512ABC-123456-X"[1..].to_vec());
    }

    #[test]
    fn address_roundtrip() {
        let ip: std::net::Ipv4Addr = "192.168.1.250".parse().unwrap();
        let a = encode_address(ip, 32108);
        assert_eq!(read_address(&a, 0), (ip, 32108));
    }

    #[test]
    fn frame() {
        let m = frame_message(PING, &[1, 2]);
        assert_eq!(m, vec![0xF1, 0xE0, 0, 2, 1, 2]);
        assert!(is_magic_prefix(b"XZ"));
        assert!(!is_magic_prefix(b"XA"));
    }
}
