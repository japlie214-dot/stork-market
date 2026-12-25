use anyhow::{Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use p256::{
    SecretKey,
    ecdsa::SigningKey,
    pkcs8::{DecodePrivateKey, PrivateKeyInfoRef},
};

use crate::kraken::go_base64;

/// Either the legacy/Advanced ES256 EC key or the newer CDP Ed25519 key.
/// Coinbase issues both under an organizations/.../apiKeys/... name; only the
/// secret encoding differs.
pub(crate) enum CoinbaseKey {
    Ec(SigningKey),
    Ed(ed25519_dalek::SigningKey),
}

/// The next line without its trailing blanks, and what follows it.
fn pem_line(data: &[u8]) -> (&[u8], &[u8]) {
    let (mut line, rest) = match data.iter().position(|&b| b == b'\n') {
        Some(i) => (&data[..i], &data[i + 1..]),
        None => (data, &data[data.len()..]),
    };
    if data.len() > line.len() {
        line = line.strip_suffix(b"\r").unwrap_or(line);
    }
    while let [head @ .., b' ' | b'\t'] = line {
        line = head;
    }
    (line, rest)
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len()).position(|w| w == needle)
}

/// Go's `pem.Decode`: the first well-formed block's bytes, and what follows.
pub(crate) fn pem_decode_block(data: &[u8]) -> (Option<Vec<u8>>, &[u8]) {
    const BEGIN: &[u8] = b"-----BEGIN ";
    const END: &[u8] = b"-----END ";
    let mut rest = data;
    loop {
        rest = if let Some(after) = rest.strip_prefix(BEGIN) {
            after
        } else if let Some(i) = find(rest, b"\n-----BEGIN ") {
            &rest[i + 1 + BEGIN.len()..]
        } else {
            return (None, data);
        };
        let (kind, after) = pem_line(rest);
        rest = after;
        let Some(kind) = kind.strip_suffix(b"-----") else { continue };
        let mut headers = false;
        loop {
            if rest.is_empty() {
                return (None, data);
            }
            let (line, next) = pem_line(rest);
            if !line.contains(&b':') {
                break;
            }
            headers = true;
            rest = next;
        }
        let (end, trailer) = if !headers && rest.starts_with(END) {
            (0, END.len())
        } else if let Some(i) = find(rest, b"\n-----END ") {
            (i, i + 1 + END.len())
        } else {
            continue;
        };
        let trailer = &rest[trailer..];
        let Some((mine, after)) = trailer.split_at_checked(kind.len() + 5) else { continue };
        if !mine.starts_with(kind) || !mine.ends_with(b"-----") {
            continue;
        }
        let (tail, remainder) = pem_line(after);
        if !tail.is_empty() {
            continue;
        }
        let body: Vec<u8> =
            rest[..end].iter().copied().filter(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n')).collect();
        let Ok(bytes) = STANDARD.decode(body) else { continue };
        return (Some(bytes), remainder);
    }
}

pub(crate) fn parse_ec_key(der: &[u8]) -> Result<SigningKey> {
    if let Ok(key) = SecretKey::from_sec1_der(der) {
        return Ok(SigningKey::from(key));
    }
    match SecretKey::from_pkcs8_der(der) {
        Ok(key) => Ok(SigningKey::from(key)),
        // A private key, but of another algorithm or curve.
        Err(_) if PrivateKeyInfoRef::try_from(der).is_ok() => {
            Err(anyhow!("Coinbase requires a P-256 EC private key"))
        }
        Err(_) => Err(anyhow!("Invalid EC private key")),
    }
}

pub(crate) fn parse_coinbase_key(secret: &str) -> Result<CoinbaseKey> {
    if let (Some(der), _) = pem_decode_block(secret.as_bytes()) {
        return Ok(CoinbaseKey::Ec(parse_ec_key(&der)?));
    }
    // 32-byte seed followed by the 32-byte public key.
    if let Some(raw) = go_base64(secret)
        && let Ok(raw) = <[u8; 64]>::try_from(raw)
    {
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&raw[..32]);
        let key = ed25519_dalek::SigningKey::from_bytes(&seed);
        if key.verifying_key().as_bytes()[..] != raw[32..] {
            bail!("Coinbase Ed25519 public key does not match seed");
        }
        return Ok(CoinbaseKey::Ed(key));
    }
    bail!("Coinbase secret must be a PEM EC key or a base64 64-byte Ed25519 key")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kraken::testing::TEST_PEM_KEY;

    #[test]
    fn pem_and_ed25519_secrets_are_told_apart() {
        assert!(matches!(parse_coinbase_key(TEST_PEM_KEY), Ok(CoinbaseKey::Ec(_))));
        let windows = format!("  note\r\n{}", TEST_PEM_KEY.replace('\n', "\r\n"));
        assert!(matches!(parse_coinbase_key(&windows), Ok(CoinbaseKey::Ec(_))));
        let seed = [7u8; 32];
        let public = ed25519_dalek::SigningKey::from_bytes(&seed).verifying_key().to_bytes();
        let secret = STANDARD.encode([seed, public].concat());
        assert!(matches!(parse_coinbase_key(&secret), Ok(CoinbaseKey::Ed(_))));
        let wrong = STANDARD.encode([seed, seed].concat());
        let message = |s: &str| parse_coinbase_key(s).err().expect("refused").to_string();
        assert!(message(&wrong).contains("does not match seed"));
        assert!(message("hunter2").contains("PEM EC key or a base64"));
        assert!(message("-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----\n").contains("Invalid EC"));
    }
}
