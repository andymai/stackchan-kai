//! Over-the-air firmware-update image format.
//!
//! Defines the byte layout `POST /firmware/update` accepts, a parser
//! that splits an image into its header, payload, and signature
//! trailer, and the two signature checks against the keys baked into
//! the firmware. Images are signed on the host by `sc-ota` in
//! `stackchan-sim`; the partition write rides on `esp-hal-ota` in the
//! firmware.
//!
//! ## Layout
//!
//! ```text
//! +--------+---------+---------+----------------+---------+--------------------+
//! | magic  | version | length  |   payload …    | Ed25519 | SLH-DSA-SHA2-128s  |
//! | 4 B    | 4 B BE  | 4 B BE  | `length` bytes |  64 B   |      7856 B        |
//! +--------+---------+---------+----------------+---------+--------------------+
//! ```
//!
//! - `magic` — fixed `b"SCFW"` ("Stack-chan firmware"). Catches
//!   accidentally-uploaded non-OTA blobs (the `/state` JSON, the
//!   dashboard HTML, etc.) before any signature check runs.
//! - `version` — image-format version. Currently `2`. The verifier
//!   rejects every other version, so an image that carries only an
//!   Ed25519 signature (version 1) can't skip the second check.
//! - `length` — payload size in bytes (big-endian u32). Big-endian
//!   matches the existing AW88298 / RGB565 conventions on this
//!   target.
//! - `payload` — the raw `.bin` flashed to the inactive OTA
//!   partition. Length is bounded by `MAX_OTA_PAYLOAD_BYTES`.
//! - signatures — one Ed25519 and one SLH-DSA (FIPS 205) signature,
//!   both of `payload`, and both must verify. The verifier holds the
//!   two public keys embedded at firmware build time; the signing key
//!   stays on the operator's host.
//!
//! ## Why two signatures
//!
//! A quantum computer can break Ed25519, and a device in the field
//! trusts the keys it was built with for as long as it runs. SLH-DSA
//! rests only on SHA-256, and it needs far less stack to verify than
//! ML-DSA: about 27 KiB, measured on `x86_64` and not on the ESP32-S3.
//! The firmware's main stack is under 90 KiB. Ed25519 stays because it
//! is the older and better-tested of the two, so an update needs a
//! break of both.
//!
//! ## Why a custom format
//!
//! ESP-IDF's signed-image format embeds the signature inside the
//! `app_desc` region; cross-checking that needs the bootloader's
//! verification routine, which is a heavy dependency for a Rust
//! firmware. Rolling our own at the application layer keeps the
//! verification path under our control and lets us evolve the
//! format independently of the bootloader.
//!
//! ## Test strategy
//!
//! [`parse_image`] and [`parse_and_verify`] are fully host-testable.
//! The parsing tests pin every length / magic / version corner case;
//! the verify tests cover matching keys, a wrong key and a tampered
//! signature for each algorithm, a tampered payload, and an all-zero
//! public key.

/// Magic prefix that identifies an `SCFW` (Stack-chan firmware) OTA
/// image. Catches accidentally-uploaded non-OTA blobs before any
/// signature check runs.
pub const OTA_MAGIC: [u8; 4] = *b"SCFW";

/// Current image-format version. Bumped whenever the layout changes;
/// the verifier rejects unknown versions so old firmwares can't
/// silently accept a newer image they wouldn't understand.
pub const OTA_FORMAT_VERSION: u32 = 2;

/// Length of an Ed25519 signature in bytes.
const ED25519_SIGNATURE_LEN: usize = 64;

/// Length of an SLH-DSA-SHA2-128s signature in bytes.
const SLH_DSA_SIGNATURE_LEN: usize = 7856;

/// Length of the signature trailer: Ed25519, then SLH-DSA-SHA2-128s.
pub const OTA_SIGNATURE_LEN: usize = ED25519_SIGNATURE_LEN + SLH_DSA_SIGNATURE_LEN;

/// Length of the fixed image header: magic (4) + version (4) +
/// payload-length (4).
pub const OTA_HEADER_LEN: usize = 12;

/// Hard cap on the OTA payload size.
///
/// The firmware holds the whole image in PSRAM until the signature
/// verifies, so this cap, not the OTA slot size in the firmware's
/// `partitions.csv`, bounds an update. It also stops a malicious
/// `length` field claiming a multi-gigabyte payload from exhausting
/// memory before the signature check can run.
pub const MAX_OTA_PAYLOAD_BYTES: u32 = 4 * 1024 * 1024;

/// Errors returned by [`parse_image`].
///
/// `POST /firmware/update` answers every variant with
/// `400 Bad Request`. An oversized body never reaches the parser: the
/// route compares `Content-Length` against the cap first and returns
/// `413 Payload Too Large`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OtaError {
    /// Image shorter than `OTA_HEADER_LEN + OTA_SIGNATURE_LEN`.
    TooShort,
    /// First four bytes weren't `OTA_MAGIC`.
    BadMagic,
    /// `version` field didn't equal `OTA_FORMAT_VERSION`.
    BadVersion(u32),
    /// `length` field exceeded `MAX_OTA_PAYLOAD_BYTES`.
    TooLarge(u32),
    /// `length` field declared a payload that doesn't fit the
    /// remaining bytes (after subtracting the header + signature),
    /// or that overshoots the input slice.
    LengthMismatch {
        /// What the header claimed.
        declared: u32,
        /// What the slice actually allows for.
        actual: u32,
    },
}

/// Validated, but not yet signature-verified, OTA image.
///
/// Both fields borrow from the input slice, so nothing copies the
/// MB-scale firmware bytes or the 8 KB of signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedImage<'a> {
    /// The version field from the header. Always equal to
    /// [`OTA_FORMAT_VERSION`] for parsed images (other values are
    /// rejected at parse time).
    pub version: u32,
    /// The raw firmware bytes that get flashed to the inactive OTA
    /// partition. Length is in `0..=MAX_OTA_PAYLOAD_BYTES`.
    pub payload: &'a [u8],
    /// The signature trailer: Ed25519, then SLH-DSA-SHA2-128s. Caller
    /// verifies both against `payload` using the build-embedded public
    /// keys.
    pub signature: &'a [u8; OTA_SIGNATURE_LEN],
}

/// Parse the image framing and return the payload + signature
/// slices, ready for signature verification.
///
/// Validates magic, version, and length bounds. Does *not* verify
/// the signature — that's the firmware-side step that pulls in the
/// crypto dep.
///
/// # Errors
///
/// See [`OtaError`] variants.
pub fn parse_image(bytes: &[u8]) -> Result<ParsedImage<'_>, OtaError> {
    if bytes.len() < OTA_HEADER_LEN + OTA_SIGNATURE_LEN {
        return Err(OtaError::TooShort);
    }
    let magic = &bytes[0..4];
    if magic != OTA_MAGIC {
        return Err(OtaError::BadMagic);
    }
    // Direct indexing rather than `try_into` on a slice — the
    // `bytes.len() < OTA_HEADER_LEN + …` check above guarantees
    // these reads are in bounds, and four-byte arrays don't need a
    // fallible conversion.
    let version = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != OTA_FORMAT_VERSION {
        return Err(OtaError::BadVersion(version));
    }
    let declared = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if declared > MAX_OTA_PAYLOAD_BYTES {
        return Err(OtaError::TooLarge(declared));
    }
    let (payload, signature) = bytes[OTA_HEADER_LEN..]
        .split_last_chunk::<OTA_SIGNATURE_LEN>()
        .ok_or(OtaError::TooShort)?;
    let actual = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    if actual != declared {
        return Err(OtaError::LengthMismatch { declared, actual });
    }
    Ok(ParsedImage {
        version,
        payload,
        signature,
    })
}

/// Build an OTA image header in-place (caller appends payload +
/// signatures). Returns the 12-byte header.
///
/// Useful for host-side tooling that wraps a `.bin` into the SCFW
/// envelope before signing. The firmware never calls this — it only
/// parses.
///
/// # Panics
///
/// Does not panic.
#[must_use]
pub fn build_header(payload_len: u32) -> [u8; OTA_HEADER_LEN] {
    let mut out = [0u8; OTA_HEADER_LEN];
    out[0..4].copy_from_slice(&OTA_MAGIC);
    out[4..8].copy_from_slice(&OTA_FORMAT_VERSION.to_be_bytes());
    out[8..12].copy_from_slice(&payload_len.to_be_bytes());
    out
}

/// Length of an Ed25519 public key in bytes.
const ED25519_PUBLIC_KEY_LEN: usize = 32;

/// Length of the public keys in bytes: Ed25519 (32), then
/// SLH-DSA-SHA2-128s (32).
pub const OTA_PUBLIC_KEY_LEN: usize = 2 * ED25519_PUBLIC_KEY_LEN;

/// Failure modes for `verify_signatures`.
///
/// `MalformedKey` is the only structurally-impossible variant in
/// production (the firmware's build-time public key is checked
/// once at the call site); it surfaces here so host tests can
/// exercise the bad-key path without a custom panic harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum VerifyError {
    /// Public key bytes didn't decode as an Ed25519 or an SLH-DSA
    /// public key (e.g. all-zero, or otherwise structurally invalid).
    MalformedKey,
    /// A signature didn't decode as its algorithm's signature shape.
    MalformedSignature,
    /// Cryptographic check failed: a signature is well-formed but
    /// doesn't match `payload` under its half of `public_key`.
    SignatureMismatch,
}

/// Verify a parsed OTA image's Ed25519 and SLH-DSA signatures against
/// `public_key`. Returns `Ok(())` only if both are valid; the caller
/// may then commit the payload to the inactive flash slot.
///
/// The public key is the Ed25519 verify key followed by the SLH-DSA
/// one, which the operator embeds in the firmware at build time. The
/// matching signing key stays on the operator's host and never enters
/// the firmware.
///
/// `pub(crate)` — production callers use [`parse_and_verify`]
/// instead; the crate-internal split keeps the test surface
/// granular without leaking a parse-then-verify-yourself shape.
///
/// # Errors
///
/// See [`VerifyError`].
pub(crate) fn verify_signatures(
    image: &ParsedImage<'_>,
    public_key: &[u8; OTA_PUBLIC_KEY_LEN],
) -> Result<(), VerifyError> {
    let (ed25519_key, slh_dsa_key) = public_key.split_at(ED25519_PUBLIC_KEY_LEN);
    let (ed25519_sig, slh_dsa_sig) = image.signature.split_at(ED25519_SIGNATURE_LEN);

    let key = ed25519_compact::PublicKey::from_slice(ed25519_key)
        .map_err(|_| VerifyError::MalformedKey)?;
    let sig = ed25519_compact::Signature::from_slice(ed25519_sig)
        .map_err(|_| VerifyError::MalformedSignature)?;
    key.verify(image.payload, &sig)
        .map_err(|_| VerifyError::SignatureMismatch)?;

    verify_slh_dsa(image.payload, slh_dsa_key, slh_dsa_sig)
}

/// The SLH-DSA half of [`verify_signatures`], with an empty context
/// string. Kept out of line so its 8 KB signature copies aren't on the
/// stack while Ed25519 runs.
#[inline(never)]
fn verify_slh_dsa(payload: &[u8], key: &[u8], signature: &[u8]) -> Result<(), VerifyError> {
    let key = slh_dsa::VerifyingKey::<slh_dsa::Sha2_128s>::try_from(key)
        .map_err(|_| VerifyError::MalformedKey)?;
    let signature = slh_dsa::Signature::<slh_dsa::Sha2_128s>::try_from(signature)
        .map_err(|_| VerifyError::MalformedSignature)?;
    key.try_verify_with_context(payload, &[], &signature)
        .map_err(|_| VerifyError::SignatureMismatch)
}

/// Parse + verify in one shot. Convenience for HTTP handlers that
/// don't care about intermediate `ParsedImage` borrowing — most of
/// the time you just want `Ok(payload_slice)` or an error.
///
/// # Errors
///
/// [`OtaImageError`] — either a framing problem from
/// [`parse_image`] or a signature problem from the crate-internal
/// `verify_signatures`.
pub fn parse_and_verify<'a>(
    bytes: &'a [u8],
    public_key: &[u8; OTA_PUBLIC_KEY_LEN],
) -> Result<&'a [u8], OtaImageError> {
    let image = parse_image(bytes)?;
    verify_signatures(&image, public_key)?;
    Ok(image.payload)
}

/// Top-level OTA failure surface.
///
/// Either a framing error from [`parse_image`] or a verification
/// error from `verify_signatures`. Used by [`parse_and_verify`] so
/// handlers have a single error type to map onto HTTP status codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OtaImageError {
    /// Image-framing problem (magic / version / length).
    Framing(OtaError),
    /// Cryptographic problem (key / signature).
    Verify(VerifyError),
}

impl From<OtaError> for OtaImageError {
    fn from(e: OtaError) -> Self {
        Self::Framing(e)
    }
}

impl From<VerifyError> for OtaImageError {
    fn from(e: VerifyError) -> Self {
        Self::Verify(e)
    }
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::missing_docs_in_private_items,
    reason = "test-only: fixtures we just built are well-formed by construction"
)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// Build a complete SCFW image: header + payload + signatures.
    fn build_image(payload: &[u8], signature: &[u8; OTA_SIGNATURE_LEN]) -> Vec<u8> {
        let mut out = Vec::new();
        #[allow(clippy::cast_possible_truncation)]
        let len = payload.len() as u32;
        out.extend_from_slice(&build_header(len));
        out.extend_from_slice(payload);
        out.extend_from_slice(signature);
        out
    }

    #[test]
    fn parse_round_trips_header_payload_signature() {
        let payload = b"hello firmware";
        let signature = [0xABu8; OTA_SIGNATURE_LEN];
        let image = build_image(payload, &signature);
        let parsed = parse_image(&image).expect("valid image should parse");
        assert_eq!(parsed.version, OTA_FORMAT_VERSION);
        assert_eq!(parsed.payload, payload);
        assert_eq!(parsed.signature, &signature);
    }

    #[test]
    fn rejects_too_short_image() {
        // Anything below header + signature can't carry a payload.
        let too_short = [0u8; OTA_HEADER_LEN + OTA_SIGNATURE_LEN - 1];
        assert_eq!(parse_image(&too_short), Err(OtaError::TooShort));
    }

    #[test]
    fn rejects_bad_magic() {
        let mut image = build_image(b"x", &[0u8; OTA_SIGNATURE_LEN]);
        image[0] = b'X';
        assert_eq!(parse_image(&image), Err(OtaError::BadMagic));
    }

    #[test]
    fn rejects_unknown_version() {
        let mut image = build_image(b"x", &[0u8; OTA_SIGNATURE_LEN]);
        // Version field at bytes 4..8.
        image[4..8].copy_from_slice(&999u32.to_be_bytes());
        assert_eq!(parse_image(&image), Err(OtaError::BadVersion(999)));
    }

    #[test]
    fn rejects_oversize_payload() {
        // Build a header that *claims* an over-cap payload. We don't
        // actually allocate the bytes — the parser should reject on
        // the length field alone.
        let header = build_header(MAX_OTA_PAYLOAD_BYTES + 1);
        let mut image = Vec::new();
        image.extend_from_slice(&header);
        // Pad out to header + signature so we trip the length check
        // (rather than the too-short check) first.
        image.resize(OTA_HEADER_LEN + OTA_SIGNATURE_LEN, 0);
        assert_eq!(
            parse_image(&image),
            Err(OtaError::TooLarge(MAX_OTA_PAYLOAD_BYTES + 1))
        );
    }

    #[test]
    fn rejects_length_mismatch() {
        // Header claims 100 bytes of payload but we only ship 5.
        let mut image = Vec::new();
        image.extend_from_slice(&build_header(100));
        image.extend_from_slice(b"short"); // 5-byte "payload"
        image.extend_from_slice(&[0u8; OTA_SIGNATURE_LEN]);
        let err = parse_image(&image).expect_err("should reject mismatch");
        assert!(matches!(err, OtaError::LengthMismatch { .. }));
        if let OtaError::LengthMismatch { declared, actual } = err {
            assert_eq!(declared, 100);
            assert_eq!(actual, 5);
        }
    }

    #[test]
    fn empty_payload_is_valid() {
        // A zero-length payload is a degenerate but well-formed image.
        // The signature still has to verify (downstream); the parser
        // accepts it.
        let image = build_image(&[], &[0u8; OTA_SIGNATURE_LEN]);
        let parsed = parse_image(&image).expect("zero-length payload OK");
        assert_eq!(parsed.payload.len(), 0);
    }

    #[test]
    fn build_header_round_trips() {
        let h = build_header(42);
        assert_eq!(&h[0..4], &OTA_MAGIC);
        assert_eq!(
            u32::from_be_bytes(h[4..8].try_into().expect("4 bytes")),
            OTA_FORMAT_VERSION
        );
        assert_eq!(
            u32::from_be_bytes(h[8..12].try_into().expect("4 bytes")),
            42
        );
    }

    /// Signing keys derived from an in-test seed. Both crates derive
    /// deterministically, so this gives reproducible public-key bytes
    /// across machines and CI runs without shipping pre-computed bytes
    /// that drift if a dep changes.
    struct TestKeys {
        ed25519: ed25519_compact::KeyPair,
        slh_dsa: slh_dsa::SigningKey<slh_dsa::Sha2_128s>,
    }

    impl TestKeys {
        fn new(seed: u8) -> Self {
            let ed25519_seed =
                ed25519_compact::Seed::from_slice(&[seed; 32]).expect("seed length is 32");
            Self {
                ed25519: ed25519_compact::KeyPair::from_seed(ed25519_seed),
                slh_dsa: slh_dsa::SigningKey::slh_keygen_internal(
                    &[seed; 16],
                    &[seed.wrapping_add(1); 16],
                    &[seed.wrapping_add(2); 16],
                ),
            }
        }

        fn public(&self) -> [u8; OTA_PUBLIC_KEY_LEN] {
            let slh_dsa: &slh_dsa::VerifyingKey<_> = self.slh_dsa.as_ref();
            let mut out = [0u8; OTA_PUBLIC_KEY_LEN];
            out[..ED25519_PUBLIC_KEY_LEN].copy_from_slice(self.ed25519.pk.as_ref());
            out[ED25519_PUBLIC_KEY_LEN..].copy_from_slice(&slh_dsa.to_bytes());
            out
        }

        fn sign(&self, payload: &[u8]) -> Vec<u8> {
            let slh_dsa = self
                .slh_dsa
                .try_sign_with_context(payload, &[], None)
                .expect("empty context is valid");
            let mut signature = [0u8; OTA_SIGNATURE_LEN];
            signature[..ED25519_SIGNATURE_LEN]
                .copy_from_slice(self.ed25519.sk.sign(payload, None).as_ref());
            signature[ED25519_SIGNATURE_LEN..].copy_from_slice(&slh_dsa.to_bytes());
            build_image(payload, &signature)
        }
    }

    const MISMATCH: OtaImageError = OtaImageError::Verify(VerifyError::SignatureMismatch);

    #[test]
    fn verify_accepts_signatures_from_matching_keys() {
        let keys = TestKeys::new(7);
        let image = keys.sign(b"firmware bytes here");
        assert_eq!(
            parse_and_verify(&image, &keys.public()),
            Ok(&b"firmware bytes here"[..])
        );
    }

    #[test]
    fn verify_needs_both_keys_to_match() {
        let keys = TestKeys::new(7);
        let image = keys.sign(b"firmware");
        let other = TestKeys::new(42).public();
        for half in [
            0..ED25519_PUBLIC_KEY_LEN,
            ED25519_PUBLIC_KEY_LEN..OTA_PUBLIC_KEY_LEN,
        ] {
            let mut mixed = keys.public();
            mixed[half.clone()].copy_from_slice(&other[half]);
            assert_eq!(parse_and_verify(&image, &mixed), Err(MISMATCH));
        }
    }

    #[test]
    fn verify_rejects_tampered_payload() {
        let keys = TestKeys::new(7);
        let mut image = keys.sign(b"firmware bytes here");
        image[OTA_HEADER_LEN + 4] ^= 0xFF;
        assert_eq!(parse_and_verify(&image, &keys.public()), Err(MISMATCH));
    }

    #[test]
    fn verify_needs_both_signatures_to_cover_the_payload() {
        let keys = TestKeys::new(7);
        let old = keys.sign(b"firmware A");
        let new = keys.sign(b"firmware B");
        let ed25519 = new.len() - OTA_SIGNATURE_LEN;
        let slh_dsa = ed25519 + ED25519_SIGNATURE_LEN;
        for stale in [ed25519..slh_dsa, slh_dsa..new.len()] {
            let mut image = new.clone();
            image[stale.clone()].copy_from_slice(&old[stale]);
            assert_eq!(parse_and_verify(&image, &keys.public()), Err(MISMATCH));
        }
    }

    /// The Ed25519 signature alone must never be enough: with it intact,
    /// a flipped bit anywhere in the SLH-DSA part rejects the image.
    #[test]
    fn verify_rejects_a_tampered_slh_dsa_signature() {
        let keys = TestKeys::new(7);
        let image = keys.sign(b"firmware");
        let start = image.len() - SLH_DSA_SIGNATURE_LEN;
        for offset in [start, start + SLH_DSA_SIGNATURE_LEN / 2, image.len() - 1] {
            let mut image = image.clone();
            image[offset] ^= 0x01;
            assert_eq!(parse_and_verify(&image, &keys.public()), Err(MISMATCH));
        }
    }

    #[test]
    fn verify_rejects_a_tampered_ed25519_signature() {
        let keys = TestKeys::new(7);
        let mut image = keys.sign(b"firmware");
        let last = image.len() - SLH_DSA_SIGNATURE_LEN - 1;
        image[last] ^= 0xFF;
        // ed25519-compact may surface either a malformed-signature
        // shape error or a signature-mismatch depending on which bit
        // flipped — both are acceptable rejection paths.
        assert!(matches!(
            parse_and_verify(&image, &keys.public()),
            Err(OtaImageError::Verify(
                VerifyError::SignatureMismatch | VerifyError::MalformedSignature
            ))
        ));
    }

    #[test]
    fn rejects_a_version_1_image() {
        let keys = TestKeys::new(7);
        let payload = b"firmware";
        let mut image = build_image(payload, &[0u8; OTA_SIGNATURE_LEN]);
        image[4..8].copy_from_slice(&1u32.to_be_bytes());
        image.truncate(OTA_HEADER_LEN + payload.len());
        image.extend_from_slice(keys.ed25519.sk.sign(payload, None).as_ref());
        assert!(parse_and_verify(&image, &keys.public()).is_err());

        image.resize(OTA_HEADER_LEN + payload.len() + OTA_SIGNATURE_LEN, 0);
        assert_eq!(
            parse_and_verify(&image, &keys.public()),
            Err(OtaImageError::Framing(OtaError::BadVersion(1)))
        );
    }

    #[test]
    fn verify_rejects_all_zero_public_key() {
        let image = TestKeys::new(7).sign(b"firmware");
        // ed25519-compact accepts the all-zero point as structurally
        // valid but the signature won't verify under it. Either
        // rejection path is acceptable.
        assert!(matches!(
            parse_and_verify(&image, &[0u8; OTA_PUBLIC_KEY_LEN]),
            Err(OtaImageError::Verify(
                VerifyError::MalformedKey | VerifyError::SignatureMismatch
            ))
        ));
    }
}
