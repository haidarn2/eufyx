//! The primitives the eufy cloud and P2P protocols use (Kotlin `Crypto.kt`, from the SDK's `core/crypto.js` and
//! `p2p/codec.js`), on RustCrypto.

use aes::cipher::{BlockDecrypt, BlockDecryptMut, BlockEncrypt, BlockEncryptMut, KeyInit, KeyIvInit};
use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use hmac::{Hmac, Mac};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use rand::RngCore;
use sha2::Sha256;

pub(crate) fn random_bytes(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    rand::rngs::OsRng.fill_bytes(&mut v);
    v
}

pub(crate) fn md5_hex(s: &str) -> String {
    use md5::Digest;
    crate::bytes::hex(&md5::Md5::digest(s.as_bytes()))
}

pub(crate) fn hmac_sha256(key: &[u8], data: &[&[u8]]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac key");
    for d in data { m.update(d); }
    m.finalize().into_bytes().into()
}

// ---- AES ----------------------------------------------------------------------------------------

/// AES-CBC with a 16- or 32-byte key; `pkcs7` pads (else the input must be whole blocks).
pub(crate) fn aes_cbc_encrypt(key: &[u8], iv: &[u8], plain: &[u8], pkcs7: bool) -> Vec<u8> {
    use cbc::cipher::block_padding::{NoPadding, Pkcs7};
    match (key.len(), pkcs7) {
        (16, true) => cbc::Encryptor::<aes::Aes128>::new_from_slices(key, iv).unwrap().encrypt_padded_vec_mut::<Pkcs7>(plain),
        (16, false) => cbc::Encryptor::<aes::Aes128>::new_from_slices(key, iv).unwrap().encrypt_padded_vec_mut::<NoPadding>(plain),
        (32, true) => cbc::Encryptor::<aes::Aes256>::new_from_slices(key, iv).unwrap().encrypt_padded_vec_mut::<Pkcs7>(plain),
        (32, false) => cbc::Encryptor::<aes::Aes256>::new_from_slices(key, iv).unwrap().encrypt_padded_vec_mut::<NoPadding>(plain),
        _ => panic!("AES key must be 16 or 32 bytes"),
    }
}

pub(crate) fn aes_cbc_decrypt(key: &[u8], iv: &[u8], ct: &[u8], pkcs7: bool) -> Option<Vec<u8>> {
    use cbc::cipher::block_padding::{NoPadding, Pkcs7};
    if iv.len() != 16 { return None; }
    match (key.len(), pkcs7) {
        (16, true) => cbc::Decryptor::<aes::Aes128>::new_from_slices(key, iv).ok()?.decrypt_padded_vec_mut::<Pkcs7>(ct).ok(),
        (16, false) => cbc::Decryptor::<aes::Aes128>::new_from_slices(key, iv).ok()?.decrypt_padded_vec_mut::<NoPadding>(ct).ok(),
        (32, true) => cbc::Decryptor::<aes::Aes256>::new_from_slices(key, iv).ok()?.decrypt_padded_vec_mut::<Pkcs7>(ct).ok(),
        (32, false) => cbc::Decryptor::<aes::Aes256>::new_from_slices(key, iv).ok()?.decrypt_padded_vec_mut::<NoPadding>(ct).ok(),
        _ => None,
    }
}

/// AES-ECB, no padding (a trailing partial block is left out). 16- or 32-byte key.
pub(crate) fn aes_ecb(encrypt: bool, key: &[u8], data: &[u8]) -> Vec<u8> {
    let n = data.len() / 16 * 16;
    let mut out = data[..n].to_vec();
    fn run<C: BlockEncrypt + BlockDecrypt + aes::cipher::BlockSizeUser<BlockSize = aes::cipher::consts::U16>>(c: C, encrypt: bool, out: &mut [u8]) {
        for blk in out.chunks_exact_mut(16) {
            let b = aes::Block::from_mut_slice(blk);
            if encrypt { c.encrypt_block(b) } else { c.decrypt_block(b) }
        }
    }
    match key.len() {
        16 => run(aes::Aes128::new_from_slice(key).unwrap(), encrypt, &mut out),
        32 => run(aes::Aes256::new_from_slice(key).unwrap(), encrypt, &mut out),
        24 => run(aes::Aes192::new_from_slice(key).unwrap(), encrypt, &mut out),
        _ => panic!("AES key must be 16, 24 or 32 bytes"),
    }
    out
}

/// Zero-pad to a whole number of 16-byte blocks (at least one), as the P2P level-1 layer does.
pub(crate) fn zero_pad16(data: &[u8]) -> Vec<u8> {
    let size = if data.len() < 16 { 16 } else { data.len().div_ceil(16) * 16 };
    let mut v = data.to_vec();
    v.resize(size, 0);
    v
}

pub(crate) const GCM_AAD: &[u8] = b"eufy security";

/// AES-256-GCM seal with AAD; returns (tag, ciphertext).
pub(crate) fn gcm_seal(key: &[u8], nonce: &[u8], aad: &[u8], plain: &[u8]) -> ([u8; 16], Vec<u8>) {
    let c = Aes256Gcm::new_from_slice(key).expect("gcm key");
    let mut buf = plain.to_vec();
    let tag = c.encrypt_in_place_detached(Nonce::from_slice(nonce), aad, &mut buf).expect("gcm seal");
    (tag.into(), buf)
}

/// A reusable AES-256-GCM opener (the key schedule is computed once per key).
pub(crate) struct GcmKey(Aes256Gcm);

impl GcmKey {
    pub fn new(key: &[u8]) -> Option<GcmKey> { Aes256Gcm::new_from_slice(key).ok().map(GcmKey) }
    /// Open where the tag is stored apart from the ciphertext (eufy puts it in front). None on a bad tag.
    pub fn open(&self, nonce: &[u8], aad: &[u8], tag: &[u8], ct: &[u8]) -> Option<Vec<u8>> {
        if nonce.len() != 12 || tag.len() != 16 { return None; }
        let mut buf = ct.to_vec();
        self.0.decrypt_in_place_detached(Nonce::from_slice(nonce), aad, &mut buf, Tag::from_slice(tag)).ok()?;
        Some(buf)
    }
}

// ---- P-256 --------------------------------------------------------------------------------------

pub(crate) struct EcPair { pub secret: SecretKey }

impl EcPair {
    pub fn generate() -> EcPair { EcPair { secret: SecretKey::random(&mut rand::rngs::OsRng) } }
    /// 65-byte uncompressed point (04 || X || Y).
    pub fn public_uncompressed(&self) -> Vec<u8> { self.secret.public_key().to_encoded_point(false).as_bytes().to_vec() }
    pub fn public_compressed(&self) -> Vec<u8> { self.secret.public_key().to_encoded_point(true).as_bytes().to_vec() }
}

/// An EC private key from hex: a raw scalar (≤ 33 bytes) or PKCS#8 / SEC1 DER.
pub(crate) fn ec_private_from_hex(h: &str) -> Option<SecretKey> {
    let b = crate::bytes::unhex(h);
    if b.len() <= 33 {
        let raw: Vec<u8> = if b.len() == 33 { b[1..].to_vec() } else { let mut v = vec![0u8; 32 - b.len()]; v.extend_from_slice(&b); v };
        return SecretKey::from_slice(&raw).ok();
    }
    use p256::pkcs8::DecodePrivateKey;
    SecretKey::from_pkcs8_der(&b).ok().or_else(|| SecretKey::from_sec1_der(&b).ok())
}

/// SEC1 point: 04||X||Y, 02/03||X, or a bare 64-byte X||Y.
pub(crate) fn ec_public(point: &[u8]) -> Option<PublicKey> {
    if point.len() == 64 {
        let mut v = Vec::with_capacity(65);
        v.push(4);
        v.extend_from_slice(point);
        return PublicKey::from_sec1_bytes(&v).ok();
    }
    PublicKey::from_sec1_bytes(point).ok()
}

/// ECDH: the shared X coordinate, 32 bytes (what Node's `computeSecret` answers).
pub(crate) fn ecdh(secret: &SecretKey, peer: &PublicKey) -> [u8; 32] {
    let s = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());
    let mut out = [0u8; 32];
    out.copy_from_slice(s.raw_secret_bytes());
    out
}

// ---- eufy ECIES (SDK `eufyKdf` / `eciesUnwrap` / `eciesWrap`) ------------------------------------

const ECIES: &[u8] = b"ECIES";

pub(crate) fn eufy_kdf(shared: &[u8], out_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(out_len + 32);
    let mut t: Vec<u8> = ECIES.to_vec();
    while out.len() < out_len {
        t = hmac_sha256(shared, &[&t]).to_vec();
        out.extend_from_slice(&hmac_sha256(shared, &[&t, ECIES]));
    }
    out.truncate(out_len);
    out
}

/// Unwrap `[ephemeral pub 33][iv 16][ct 48][hmac 32?]` with our P-256 private key. `verify_hmac` checks
/// HMAC-SHA256(kdf[16..48], iv||ct); `pkcs7` strips a valid PKCS#7 pad. None on any failure.
pub(crate) fn ecies_unwrap(env: &[u8], secret: &SecretKey, verify_hmac: bool, pkcs7: bool) -> Option<Vec<u8>> {
    let min = 33 + 16 + 48 + if verify_hmac { 32 } else { 0 };
    if env.len() < min { return None; }
    let shared = ecdh(secret, &ec_public(&env[..33])?);
    let kdf = eufy_kdf(&shared, 48);
    if verify_hmac {
        let tag = hmac_sha256(&kdf[16..48], &[&env[33..97]]);
        let mut diff = 0u8;
        for i in 0..32 { diff |= tag[i] ^ env[97 + i]; }
        if diff != 0 { return None; }
    }
    let mut full = aes_cbc_decrypt(&kdf[..16], &env[33..49], &env[49..97], false)?;
    if pkcs7 {
        let pad = *full.last()? as usize;
        if (1..=16).contains(&pad) && full[full.len() - pad..].iter().all(|&x| x as usize == pad) { full.truncate(full.len() - pad); }
    }
    Some(full)
}

#[allow(dead_code)]
pub(crate) fn ecies_wrap(plain: &[u8], peer: &PublicKey) -> Vec<u8> {
    let eph = EcPair::generate();
    let iv = random_bytes(16);
    let kdf = eufy_kdf(&ecdh(&eph.secret, peer), 48);
    let ct = aes_cbc_encrypt(&kdf[..16], &iv, plain, true);
    let tag = hmac_sha256(&kdf[16..48], &[&iv, &ct]);
    let mut out = eph.public_compressed();
    out.extend_from_slice(&iv);
    out.extend_from_slice(&ct);
    out.extend_from_slice(&tag);
    out
}

// ---- RSA (own-session cameras: the live start offers a 1024-bit modulus; frames carry a PKCS#1-wrapped key) ----

pub(crate) struct RsaPair { pub key: rsa::RsaPrivateKey, pub modulus_hex: String }

pub(crate) fn generate_rsa1024() -> Option<RsaPair> {
    use rsa::traits::PublicKeyParts;
    let key = rsa::RsaPrivateKey::new(&mut rand::rngs::OsRng, 1024).ok()?;
    let n = key.n().to_bytes_be();
    Some(RsaPair { modulus_hex: crate::bytes::hex(&n), key })
}

pub(crate) fn rsa_pkcs1_decrypt(key: &rsa::RsaPrivateKey, data: &[u8]) -> Option<Vec<u8>> {
    key.decrypt(rsa::Pkcs1v15Encrypt, data).ok()
}

/// An RSA private key as the cloud's `get_ciphers` gives it: PEM (PKCS#8 or PKCS#1) or base64 PKCS#8 DER.
pub(crate) fn rsa_private_from_text(text: &str) -> Option<rsa::RsaPrivateKey> {
    use rsa::pkcs1::DecodeRsaPrivateKey;
    use rsa::pkcs8::DecodePrivateKey;
    let t = text.trim();
    if t.contains("-----BEGIN") {
        return rsa::RsaPrivateKey::from_pkcs8_pem(t).ok().or_else(|| rsa::RsaPrivateKey::from_pkcs1_pem(t).ok());
    }
    let der = crate::bytes::base64_lenient(t)?;
    rsa::RsaPrivateKey::from_pkcs8_der(&der).ok().or_else(|| rsa::RsaPrivateKey::from_pkcs1_der(&der).ok())
}

/// The AES-128-ECB level-2 key in an RSA-kind CMD_GATEWAYINFO (SDK `deriveLevel2KeyFromRsaGatewayInfo`): RSA without
/// padding over `gw[4 .. 4 + modulus bytes]`, then a PKCS#1 type-2 block read by hand (`00 02`, a zero separator at
/// index 10 or later, a 16-byte key after it).
pub(crate) fn rsa_gateway_key(gw: &[u8], rsa_private: &str) -> Option<[u8; 16]> {
    use rsa::traits::{PrivateKeyParts, PublicKeyParts};
    let key = rsa_private_from_text(rsa_private)?;
    let len = key.size();
    if gw.len() < 4 + len { return None; }
    let c = rsa::BigUint::from_bytes_be(&gw[4..4 + len]);
    if &c >= key.n() { return None; }
    let m = c.modpow(key.d(), key.n()).to_bytes_be();
    if m.len() > len { return None; }
    let mut block = vec![0u8; len - m.len()];
    block.extend_from_slice(&m);
    pkcs1_type2_key(&block)
}

/// The session key in a PKCS#1 v1.5 type-2 block, by the SDK's rules.
pub(crate) fn pkcs1_type2_key(block: &[u8]) -> Option<[u8; 16]> {
    if block.len() < 12 || block[0] != 0 || block[1] != 2 { return None; }
    let sep = block[2..].iter().position(|&b| b == 0)? + 2;
    if sep < 10 { return None; }
    let k = &block[sep + 1..];
    if k.len() != 16 { return None; }
    let mut out = [0u8; 16];
    out.copy_from_slice(k);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ecies_roundtrip() {
        let me = EcPair::generate();
        let wrapped = ecies_wrap(&[7u8; 32], &me.secret.public_key());
        // [33][16][48][32]: a 32-byte payload pads to 48.
        assert_eq!(wrapped.len(), 129);
        let plain = ecies_unwrap(&wrapped, &me.secret, true, true).unwrap();
        assert_eq!(plain, vec![7u8; 32]);
    }

    #[test]
    fn gcm_roundtrip() {
        let key = [3u8; 32];
        let nonce = [9u8; 12];
        let (tag, ct) = gcm_seal(&key, &nonce, GCM_AAD, b"hello world");
        let g = GcmKey::new(&key).unwrap();
        assert_eq!(g.open(&nonce, GCM_AAD, &tag, &ct).unwrap(), b"hello world");
        assert!(g.open(&nonce, b"x", &tag, &ct).is_none());
    }

    #[test]
    fn ecb_and_cbc() {
        let k = [1u8; 16];
        let p = zero_pad16(b"abc");
        assert_eq!(aes_ecb(false, &k, &aes_ecb(true, &k, &p)), p);
        let iv = [2u8; 16];
        let c = aes_cbc_encrypt(&k, &iv, b"some text", true);
        assert_eq!(aes_cbc_decrypt(&k, &iv, &c, true).unwrap(), b"some text");
    }

    #[test]
    fn rsa_gateway() {
        use rsa::pkcs8::EncodePrivateKey;
        use rsa::traits::PublicKeyParts;
        let pair = generate_rsa1024().unwrap();
        let session = [0x5Au8; 16];
        let ct = pair.key.to_public_key().encrypt(&mut rand::rngs::OsRng, rsa::Pkcs1v15Encrypt, &session).unwrap();
        assert_eq!(ct.len(), pair.key.size());
        let mut gw = vec![0x34, 0x12, 0, 0];
        gw.extend_from_slice(&ct);
        let der = pair.key.to_pkcs8_der().unwrap();
        let b64 = crate::bytes::b64(der.as_bytes());
        assert_eq!(rsa_gateway_key(&gw, &b64), Some(session));
        let pem = pair.key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap();
        assert_eq!(rsa_gateway_key(&gw, pem.as_str()), Some(session));
        assert_eq!(rsa_gateway_key(&gw[..20], &b64), None);
        // The block rules.
        let mut b = vec![0u8, 2];
        b.extend_from_slice(&[7u8; 9]);
        b.push(0);
        b.extend_from_slice(&[1u8; 16]);
        assert_eq!(pkcs1_type2_key(&b), Some([1u8; 16]));
        b[1] = 1;
        assert_eq!(pkcs1_type2_key(&b), None);
        let mut short = vec![0u8, 2, 9, 9, 0];
        short.extend_from_slice(&[1u8; 16]);
        assert_eq!(pkcs1_type2_key(&short), None);
    }

    #[test]
    fn private_key_forms() {
        let p = EcPair::generate();
        let raw = p.secret.to_bytes();
        let back = ec_private_from_hex(&crate::bytes::hex(&raw)).unwrap();
        assert_eq!(back.to_bytes(), raw);
        let pt = p.public_uncompressed();
        assert!(ec_public(&pt[1..]).is_some());
        assert!(ec_public(&p.public_compressed()).is_some());
    }
}
