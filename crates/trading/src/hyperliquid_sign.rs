//! Lightweight Hyperliquid L1 action signing: only secp256k1, legacy Keccak and
//! msgpack (field order matters) are needed.

use anyhow::{Result, anyhow, bail};
use k256::ecdsa::SigningKey;
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

use crate::types::number;

// The action is hashed as msgpack with its fields in declaration order
// (`rmp_serde::to_vec_named`): do not reorder them.

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct HlSignature {
    pub r: String,
    pub s: String,
    pub v: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HlOrderTypeLimit {
    pub tif: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HlOrderTypeTrigger {
    #[serde(rename = "isMarket")]
    pub is_market: bool,
    #[serde(rename = "triggerPx")]
    pub trigger_px: String,
    pub tpsl: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HlOrderType {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<HlOrderTypeLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<HlOrderTypeTrigger>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HlOrderWire {
    #[serde(rename = "a")]
    pub asset: i64,
    #[serde(rename = "b")]
    pub is_buy: bool,
    #[serde(rename = "p")]
    pub price: String,
    #[serde(rename = "s")]
    pub size: String,
    #[serde(rename = "r")]
    pub reduce_only: bool,
    #[serde(rename = "t")]
    pub order_type: HlOrderType,
    #[serde(rename = "c", skip_serializing_if = "Option::is_none")]
    pub cloid: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HlOrderAction {
    #[serde(rename = "type")]
    pub kind: String,
    pub orders: Vec<HlOrderWire>,
    pub grouping: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HlCancel {
    #[serde(rename = "a")]
    pub asset: i64,
    #[serde(rename = "o")]
    pub order_id: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HlCancelByCloid {
    pub asset: i64,
    pub cloid: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub(crate) enum HlCancelEntry {
    ByOrder(HlCancel),
    ByCloid(HlCancelByCloid),
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HlCancelAction {
    #[serde(rename = "type")]
    pub kind: String,
    pub cancels: Vec<HlCancelEntry>,
}

pub(crate) fn keccak256(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Keccak256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

pub(crate) fn abi_word(v: &[u8]) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[32 - v.len()..].copy_from_slice(v);
    w
}

pub(crate) fn abi_uint(v: u64) -> [u8; 32] {
    abi_word(&v.to_be_bytes())
}

/// Mirrors the Python SDK: msgpack(action, declaration order) || nonce(8, big
/// endian) || vault flag 0x00, then keccak256.
pub(crate) fn hl_action_hash<A: Serialize>(action: &A, nonce: i64) -> Result<[u8; 32]> {
    let packed = rmp_serde::to_vec_named(action)?;
    if nonce < 0 {
        bail!("Invalid Hyperliquid nonce");
    }
    Ok(keccak256(&[&packed, &(nonce as u64).to_be_bytes(), &[0x00]])) // no vault address
}

/// The EIP-712 digest Hyperliquid signs for an L1 action.
pub(crate) fn hl_sign_digest<A: Serialize>(action: &A, nonce: i64, mainnet: bool) -> Result<[u8; 32]> {
    let hash = hl_action_hash(action, nonce)?;
    let source: &[u8] = if mainnet { b"a" } else { b"b" }; // b is testnet
    // Phantom agent EIP-712 typed data:
    // domain: Exchange(string), "1", chainId 1337, zero verifying contract
    // struct: Agent(string source, bytes32 connectionId)
    let domain_type =
        keccak256(&[b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"]);
    let agent_type = keccak256(&[b"Agent(string source,bytes32 connectionId)"]);
    let domain = keccak256(&[
        &domain_type,
        &keccak256(&[b"Exchange"]),
        &keccak256(&[b"1"]),
        &abi_uint(1337),
        &[0u8; 32],
    ]);
    let structure = keccak256(&[&agent_type, &keccak256(&[source]), &abi_word(&hash)]);
    Ok(keccak256(&[&[0x19, 0x01], &domain, &structure]))
}

/// Ethereum's recovery-id offset (27 for recovery id 0).
const RECOVERY_OFFSET: i64 = 27;

/// RFC 6979 deterministic, canonical low-s. About half of all signatures need
/// V=28; a fixed 27 fails verification at the venue.
pub(crate) fn hl_sign_action<A: Serialize>(
    key: &SigningKey,
    action: &A,
    nonce: i64,
    mainnet: bool,
) -> Result<HlSignature> {
    let digest = hl_sign_digest(action, nonce, mainnet)?;
    let (signature, recovery) = key.sign_prehash_recoverable(&digest);
    let bytes = signature.to_bytes();
    Ok(HlSignature {
        r: format!("0x{}", hex::encode(&bytes[..32])),
        s: format!("0x{}", hex::encode(&bytes[32..])),
        v: i64::from(recovery.to_byte()) + RECOVERY_OFFSET,
    })
}

/// The order of the secp256k1 group.
const GROUP_ORDER: &[u8] = b"fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141";

pub(crate) fn hl_private_key(secret: &str) -> Result<SigningKey> {
    let invalid = || anyhow!("Invalid Hyperliquid private key");
    let trimmed = secret.trim();
    let bytes = hex::decode(trimmed.strip_prefix("0x").unwrap_or(trimmed)).map_err(|_| invalid())?;
    if bytes.len() != 32 {
        return Err(invalid());
    }
    // As the Go library: a value past the group order is reduced, not refused.
    let order = BigUint::parse_bytes(GROUP_ORDER, 16).ok_or_else(invalid)?;
    let reduced = (BigUint::from_bytes_be(&bytes) % order).to_bytes_be();
    SigningKey::from_slice(&abi_word(&reduced)).map_err(|_| invalid())
}

/// 10^n, correctly rounded like Go's `math.Pow10` table (`powi` drifts for
/// negative n).
fn pow10(n: i64) -> f64 {
    format!("1e{n}").parse().unwrap_or(f64::NAN)
}

/// A finite positive float, or `message`.
fn positive_float(s: &str, message: &'static str) -> Result<f64> {
    match s.trim().parse::<f64>() {
        Ok(f) if f.is_finite() && f > 0.0 => Ok(f),
        _ => Err(anyhow!(message)),
    }
}

fn trim_zeros(s: &str) -> &str {
    s.trim_end_matches('0').trim_end_matches('.')
}

/// Five significant figures, and no finer than `max_decimals` places.
fn round_to_tick(f: f64, max_decimals: i64) -> String {
    let tick = pow10(f.log10().floor() as i64 - 4).max(pow10(-max_decimals));
    let rounded = (f / tick).round() * tick;
    trim_zeros(&format!("{rounded:.8}")).to_owned()
}

/// Rounds a price onto Hyperliquid's tick. The venue requires both at most five
/// significant figures and no more than 6-szDecimals decimals. Taking the
/// coarser of the two keeps large prices on their 5-figure tick and stops a low
/// price such as 0.012345 (szDecimals=1) from being wired with too many
/// decimals, which the venue rejects as "Order has invalid price".
pub(crate) fn hl_wire_price(s: &str, sz_decimals: i64) -> Result<String> {
    let f = positive_float(s, "Invalid Hyperliquid price")?;
    Ok(round_to_tick(f, (6 - sz_decimals).max(0)))
}

/// Hyperliquid's spot rules: at most five significant figures and no more than
/// 8 - szDecimals decimal places.
pub(crate) fn hl_spot_wire_price(s: &str, sz_decimals: i64) -> Result<String> {
    let f = positive_float(s, "Invalid Hyperliquid spot price")?;
    Ok(round_to_tick(f, (8 - sz_decimals).max(0)))
}

/// Cuts a base-coin amount down to the coin's szDecimals, so the order never
/// exceeds the amount asked for.
pub(crate) fn hl_wire_size(s: &str, sz_decimals: i64) -> Result<String> {
    let f = positive_float(s, "Invalid Hyperliquid amount")?;
    let scale = pow10(sz_decimals.max(0));
    let rounded = (f * scale + 1e-9).floor() / scale;
    let out = trim_zeros(&format!("{rounded:.8}")).to_owned();
    if out.is_empty() || out == "0" {
        bail!("Hyperliquid amount is below the size step");
    }
    Ok(out)
}

pub(crate) fn hl_wire_float(s: &str) -> Result<String> {
    if !number(s) {
        bail!("Invalid Hyperliquid amount");
    }
    // Keep at most 8 decimals, matching the SDK's float_to_wire.
    let mut s = match s.find('.') {
        Some(i) if s.len() - i - 1 > 8 => &s[..i + 9],
        _ => s,
    };
    // Only strip trailing zeros when there is a decimal point. Stripping the
    // zeros of an integer ("100" -> "1") would wire a hundredth of the intended
    // size and silently under-fill the order.
    if s.contains('.') {
        s = trim_zeros(s);
    }
    if s.is_empty() || s == "-0" {
        s = "0";
    }
    Ok(s.to_owned())
}

#[cfg(test)]
mod tests {
    use k256::ecdsa::{RecoveryId, Signature, VerifyingKey};

    use super::*;

    const KEY: &str = "0x0123456789012345678901234567890123456789012345678901234567890123";

    fn limit(asset: i64, price: &str, size: &str, tif: &str) -> HlOrderAction {
        HlOrderAction {
            kind: "order".into(),
            orders: vec![HlOrderWire {
                asset,
                is_buy: true,
                price: price.into(),
                size: size.into(),
                reduce_only: false,
                order_type: HlOrderType { limit: Some(HlOrderTypeLimit { tif: tif.into() }), trigger: None },
                cloid: None,
            }],
            grouping: "na".into(),
        }
    }

    #[test]
    fn signature_recovery_vector() {
        let key = hl_private_key(KEY).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..12 {
            let action = HlOrderAction { kind: "order".into(), orders: vec![], grouping: "na".into() };
            let sig = hl_sign_action(&key, &action, i, true).unwrap();
            assert!(sig.v == 27 || sig.v == 28, "V={} out of range", sig.v);
            seen.insert(sig.v);
            let hash = hl_sign_digest(&action, i, true).unwrap();
            let mut compact = hex::decode(&sig.r[2..]).unwrap();
            compact.extend(hex::decode(&sig.s[2..]).unwrap());
            let public = VerifyingKey::recover_from_prehash(
                &hash,
                &Signature::from_slice(&compact).unwrap(),
                RecoveryId::from_byte((sig.v - 27) as u8).unwrap(),
            )
            .unwrap();
            assert_eq!(&public, key.verifying_key(), "i={i} V={} does not match the signer", sig.v);
        }
        assert_eq!(seen.len(), 2, "recovery must vary across actions, saw only {seen:?}");
    }

    // The vectors of Hyperliquid's own Python SDK (tests/signing_test.py): they
    // pin the msgpack bytes, the digest and the signature.
    #[test]
    fn action_hash_matches_the_python_sdk() {
        let action = limit(4, "1670.1", "0.0147", "Ioc");
        let hash = hl_action_hash(&action, 1_677_777_606_040).unwrap();
        assert_eq!(hex::encode(hash), "0fcbeda5ae3c4950a548021552a4fea2226858c4453571bf3f24ba017eac2908");
    }

    #[test]
    fn order_signature_matches_the_python_sdk() {
        let key = hl_private_key(KEY).unwrap();
        let sig = hl_sign_action(&key, &limit(1, "100", "100", "Gtc"), 0, true).unwrap();
        assert_eq!(sig.r, "0xd65369825a9df5d80099e513cce430311d7d26ddf477f5b3a33d2806b100d78e");
        assert_eq!(sig.s, "0x2b54116ff64054968aa237c20ca9ff68000f977c93289157748a3162b6ea940e");
        assert_eq!(sig.v, 28);
    }

    #[test]
    fn private_key_is_checked() {
        for bad in ["", "0x12", "zz", &"0".repeat(64)] {
            assert!(hl_private_key(bad).is_err(), "{bad:?} accepted");
        }
        assert!(hl_private_key(&format!("  {KEY} ")).is_ok());
    }
}
