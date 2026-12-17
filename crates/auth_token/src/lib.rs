//! Ed25519-signed session tokens (ADR-0079).
//!
//! Text form: `pgt1.<kid>.<claims>.<signature>`. `claims` is unpadded
//! base64url of a JSON object; `signature` is unpadded base64url of the
//! 64-byte Ed25519 signature over every byte before the last `.`. The key id
//! picks the verifying key, so keys can be rotated by listing two.
//!
//! The auth service signs; channel servers verify with public keys only.
//! Verification never panics on untrusted input and checks, in order: size
//! and shape, key id, signature, claims JSON, token type, field shapes,
//! audience, and times. Nothing in the claims is read before the signature
//! has been checked.
//!
//! A channel ticket (ADR-0083) uses the same envelope with `typ` =
//! `channel_ticket`. The World Director signs it with its own key; a channel
//! server verifies it with the Director's public keys, so neither the account
//! service nor the Director can mint the other's credential.
//!
//! An admission ticket (ADR-0089) uses `typ` = `admission_ticket`. The Lobby
//! signs `admission_request` with its own key. The Director verifies that
//! statement and signs the ticket. The Lobby never holds the Director key.
//!
//! `aud` names the world deployment the token was issued for
//! (`PURGATORY_DEPLOYMENT_ID`). A verifier is built for one audience and
//! refuses tokens for any other, so a token from one world (or a test
//! deployment sharing a key) cannot enter another.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

/// Token format version prefix.
pub const TOKEN_PREFIX: &str = "pgt1";
/// Largest token text accepted anywhere (HTTP, `Hello`). A session token is
/// about 300 bytes.
pub const MAX_TOKEN_BYTES: usize = 1024;
/// Largest decoded claims object accepted.
const MAX_CLAIMS_BYTES: usize = 512;
/// Session token lifetime issued by the auth service.
pub const SESSION_TOKEN_TTL_SECS: u64 = 10 * 60;
/// Verifiers refuse a token whose stated lifetime is longer than this.
pub const MAX_TOKEN_LIFETIME_SECS: u64 = 15 * 60;
/// Allowed disagreement between the signer's and the verifier's clocks.
pub const CLOCK_SKEW_SECS: u64 = 30;
/// `typ` of a session token.
pub const TYP_SESSION: &str = "session";
/// `typ` of a channel ticket (ADR-0083), signed by the World Director.
pub const TYP_CHANNEL_TICKET: &str = "channel_ticket";
/// `typ` of a Lobby admission request (ADR-0089). The Lobby signs it.
pub const TYP_ADMISSION_REQUEST: &str = "admission_request";
/// `typ` of an admission ticket (ADR-0089). The World Director signs it.
pub const TYP_ADMISSION_TICKET: &str = "admission_ticket";
/// Channel ticket lifetime. The lease the ticket names is held for the
/// arrival for 10 s; the ticket only has to outlive that window.
/// An admission ticket uses the same window.
pub const CHANNEL_TICKET_TTL_SECS: u64 = 15;
/// Length of a random id (`sid`, `jti`) in bytes; hex text is twice this.
pub const RANDOM_ID_BYTES: usize = 16;
/// Largest key id. Key ids are `[a-z0-9-]`, 1..=32 bytes.
pub const MAX_KEY_ID_BYTES: usize = 32;
/// Largest audience. Audiences are deployment ids: ASCII letters, digits,
/// `.`, `_` and `-`, 1..=64 bytes.
pub const MAX_AUDIENCE_BYTES: usize = 64;

const SIGNATURE_BYTES: usize = 64;
const PUBLIC_KEY_BYTES: usize = 32;

/// Why a token or key was refused. Callers log this; the wire reason a
/// client sees stays generic.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenError {
    /// Too long, not ASCII, wrong number of parts, bad prefix or encoding.
    Malformed,
    /// No configured key has this key id.
    UnknownKey,
    /// The signature does not verify.
    BadSignature,
    /// Claims are not valid JSON of the expected shape, or a field is out of range.
    InvalidClaims,
    /// The token is of another type (for example a future channel ticket).
    WrongType,
    /// The token was issued for another deployment.
    WrongAudience,
    /// `exp` is in the past (beyond the clock skew).
    Expired,
    /// `iat` is in the future (beyond the clock skew).
    NotYetValid,
    /// `exp - iat` is longer than [`MAX_TOKEN_LIFETIME_SECS`].
    LifetimeTooLong,
}

impl TokenError {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::UnknownKey => "unknown_key",
            Self::BadSignature => "bad_signature",
            Self::InvalidClaims => "invalid_claims",
            Self::WrongType => "wrong_type",
            Self::WrongAudience => "wrong_audience",
            Self::Expired => "expired",
            Self::NotYetValid => "not_yet_valid",
            Self::LifetimeTooLong => "lifetime_too_long",
        }
    }
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for TokenError {}

/// Why a key or key list could not be loaded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeyError(pub String);

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeyError {}

/// Claims of a session token. Unknown fields are refused.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionClaims {
    pub typ: String,
    /// The deployment (world) this token is for: `PURGATORY_DEPLOYMENT_ID`.
    pub aud: String,
    /// Account id (`accounts.account_id`), never zero.
    pub sub: u64,
    /// The account's login name, a valid `DevLogin` string.
    pub login: String,
    /// Session id (`account_sessions.session_id`), 32 lowercase hex chars.
    pub sid: String,
    /// Unique token id, 32 lowercase hex chars. One channel connection each.
    pub jti: String,
    /// Issued at, Unix seconds.
    pub iat: u64,
    /// Expires at, Unix seconds.
    pub exp: u64,
}

impl SessionClaims {
    /// Claims for a new session token for deployment `audience`, issued at
    /// `now` (Unix seconds).
    pub fn new(
        account_id: u64,
        login: &str,
        session_id: &str,
        audience: &str,
        now: u64,
    ) -> Result<Self, KeyError> {
        if !is_valid_audience(audience) {
            return Err(KeyError(
                "audience must be 1-64 ASCII letters, digits, dots, underscores or hyphens".into(),
            ));
        }
        Ok(Self {
            typ: TYP_SESSION.into(),
            aud: audience.into(),
            sub: account_id,
            login: login.into(),
            sid: session_id.into(),
            jti: random_id_hex()?,
            iat: now,
            exp: now.saturating_add(SESSION_TOKEN_TTL_SECS),
        })
    }

    fn validate_fields(&self) -> Result<(), TokenError> {
        let ok = self.sub != 0
            && is_valid_audience(&self.aud)
            && purgatory_common::DevLogin::parse(&self.login).is_ok()
            && is_random_id_hex(&self.sid)
            && is_random_id_hex(&self.jti);
        if ok {
            Ok(())
        } else {
            Err(TokenError::InvalidClaims)
        }
    }
}

/// Claims of a channel ticket (ADR-0083). Unknown fields are refused.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelTicketClaims {
    pub typ: String,
    /// The deployment (world) this ticket is for.
    pub aud: String,
    /// Account id, or 0 for a development login.
    pub sub: u64,
    /// The login name, a valid `DevLogin` string.
    pub login: String,
    /// Session id (32 lowercase hex chars), or empty for a development login.
    pub sid: String,
    /// Character id the lease was moved for. Never zero.
    pub chr: u64,
    /// Target channel id. Never zero.
    pub ch: u32,
    /// The lease generation the Director wrote when it moved the lease.
    pub generation: u64,
    /// Unique ticket id, 32 lowercase hex chars.
    pub jti: String,
    pub iat: u64,
    pub exp: u64,
}

/// What a ticket is issued for; [`ChannelTicketClaims::new`] adds the
/// envelope fields.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelTicketGrant {
    /// Account id, or 0 for a development login.
    pub account_id: u64,
    pub login: String,
    /// Session id hex, or empty for a development login.
    pub session_id: String,
    pub character_id: u64,
    pub channel: u32,
    pub generation: u64,
}

impl ChannelTicketClaims {
    /// Claims for a ticket for deployment `audience`, issued at `now`.
    pub fn new(grant: &ChannelTicketGrant, audience: &str, now: u64) -> Result<Self, KeyError> {
        if !is_valid_audience(audience) {
            return Err(KeyError(
                "audience must be 1-64 ASCII letters, digits, dots, underscores or hyphens".into(),
            ));
        }
        let claims = Self {
            typ: TYP_CHANNEL_TICKET.into(),
            aud: audience.into(),
            sub: grant.account_id,
            login: grant.login.clone(),
            sid: grant.session_id.clone(),
            chr: grant.character_id,
            ch: grant.channel,
            generation: grant.generation,
            jti: random_id_hex()?,
            iat: now,
            exp: now.saturating_add(CHANNEL_TICKET_TTL_SECS),
        };
        claims
            .validate_fields()
            .map_err(|_| KeyError("channel ticket grant has an invalid field".into()))?;
        Ok(claims)
    }

    /// True when the ticket was issued for a development login (no account).
    #[must_use]
    pub fn is_development(&self) -> bool {
        self.sub == 0
    }

    fn validate_fields(&self) -> Result<(), TokenError> {
        // An account ticket names its session; a development ticket has
        // neither an account nor a session.
        let identity = if self.sub == 0 {
            self.sid.is_empty()
        } else {
            is_random_id_hex(&self.sid)
        };
        let ok = identity
            && is_valid_audience(&self.aud)
            && purgatory_common::DevLogin::parse(&self.login).is_ok()
            && self.chr != 0
            && self.ch != 0
            && self.generation != 0
            && is_random_id_hex(&self.jti);
        if ok {
            Ok(())
        } else {
            Err(TokenError::InvalidClaims)
        }
    }
}

/// What an admission request names. [`AdmissionRequestClaims::new`] adds the
/// envelope. `session_id` is the Lobby occupancy credential, including for a
/// development login, so the channel can adopt that row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmissionRequestGrant {
    /// Account id, or 0 for a development login.
    pub account_id: u64,
    pub login: String,
    /// Occupancy credential, 32 lowercase hex characters.
    pub session_id: String,
    pub character_id: u64,
    pub channel: u32,
    /// Destination channel generation observed on the public directory.
    pub channel_generation: u64,
}

/// Lobby-signed statement asking the Director to mint an admission ticket.
/// Unknown fields are refused. This is not a channel ticket and not a lease.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdmissionRequestClaims {
    pub typ: String,
    pub aud: String,
    /// Account id, or 0 for a development login.
    pub sub: u64,
    pub login: String,
    /// Lobby occupancy credential. Never empty.
    pub sid: String,
    /// Character id. Never zero.
    pub chr: u64,
    /// Destination channel id. Never zero.
    pub ch: u32,
    /// Destination channel generation. Never zero.
    pub cgen: u64,
    /// One-request id, 32 lowercase hex characters.
    pub nonce: String,
    pub iat: u64,
    pub exp: u64,
}

impl AdmissionRequestClaims {
    /// Claims for deployment `audience`, issued at `now`.
    pub fn new(grant: &AdmissionRequestGrant, audience: &str, now: u64) -> Result<Self, KeyError> {
        if !is_valid_audience(audience) {
            return Err(KeyError(
                "audience must be 1-64 ASCII letters, digits, dots, underscores or hyphens".into(),
            ));
        }
        let claims = Self {
            typ: TYP_ADMISSION_REQUEST.into(),
            aud: audience.into(),
            sub: grant.account_id,
            login: grant.login.clone(),
            sid: grant.session_id.clone(),
            chr: grant.character_id,
            ch: grant.channel,
            cgen: grant.channel_generation,
            nonce: random_id_hex()?,
            iat: now,
            exp: now.saturating_add(CHANNEL_TICKET_TTL_SECS),
        };
        claims
            .validate_fields()
            .map_err(|_| KeyError("admission request has an invalid field".into()))?;
        Ok(claims)
    }

    fn validate_fields(&self) -> Result<(), TokenError> {
        let ok = is_valid_audience(&self.aud)
            && purgatory_common::DevLogin::parse(&self.login).is_ok()
            && is_random_id_hex(&self.sid)
            && self.chr != 0
            && self.ch != 0
            && self.cgen != 0
            && is_random_id_hex(&self.nonce);
        if ok {
            Ok(())
        } else {
            Err(TokenError::InvalidClaims)
        }
    }
}

/// Director-signed admission ticket. `cgen` is the destination channel
/// generation, not a character-lease generation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdmissionTicketClaims {
    pub typ: String,
    pub aud: String,
    pub sub: u64,
    pub login: String,
    pub sid: String,
    pub chr: u64,
    pub ch: u32,
    pub cgen: u64,
    pub jti: String,
    pub iat: u64,
    pub exp: u64,
}

impl AdmissionTicketClaims {
    /// A new ticket for a request the Director has already verified.
    pub fn issue(request: &AdmissionRequestClaims, now: u64) -> Result<Self, KeyError> {
        let claims = Self {
            typ: TYP_ADMISSION_TICKET.into(),
            aud: request.aud.clone(),
            sub: request.sub,
            login: request.login.clone(),
            sid: request.sid.clone(),
            chr: request.chr,
            ch: request.ch,
            cgen: request.cgen,
            jti: random_id_hex()?,
            iat: now,
            exp: now.saturating_add(CHANNEL_TICKET_TTL_SECS),
        };
        claims
            .validate_fields()
            .map_err(|_| KeyError("admission ticket has an invalid field".into()))?;
        Ok(claims)
    }

    /// True when the ticket was issued for a development login.
    #[must_use]
    pub fn is_development(&self) -> bool {
        self.sub == 0
    }

    fn validate_fields(&self) -> Result<(), TokenError> {
        let ok = is_valid_audience(&self.aud)
            && purgatory_common::DevLogin::parse(&self.login).is_ok()
            && is_random_id_hex(&self.sid)
            && self.chr != 0
            && self.ch != 0
            && self.cgen != 0
            && is_random_id_hex(&self.jti);
        if ok {
            Ok(())
        } else {
            Err(TokenError::InvalidClaims)
        }
    }
}

/// `[a-z0-9-]`, 1..=32 bytes.
#[must_use]
pub fn is_valid_key_id(kid: &str) -> bool {
    (1..=MAX_KEY_ID_BYTES).contains(&kid.len())
        && kid
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A deployment id: ASCII letters, digits, `.`, `_` or `-`, 1..=64 bytes
/// (the rule `PURGATORY_DEPLOYMENT_ID` follows).
#[must_use]
pub fn is_valid_audience(audience: &str) -> bool {
    (1..=MAX_AUDIENCE_BYTES).contains(&audience.len())
        && audience
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
}

/// 32 lowercase hex chars.
#[must_use]
pub fn is_random_id_hex(value: &str) -> bool {
    value.len() == RANDOM_ID_BYTES * 2
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 16 bytes from the OS CSPRNG as lowercase hex.
pub fn random_id_hex() -> Result<String, KeyError> {
    let mut bytes = [0u8; RANDOM_ID_BYTES];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| KeyError("system random number generator failed".into()))?;
    Ok(hex(&bytes))
}

/// Lowercase hex of `bytes`.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    out
}

/// The private half. Only the auth service holds one.
pub struct SigningKey {
    kid: String,
    pair: Ed25519KeyPair,
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningKey")
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

impl SigningKey {
    /// A new random key as PKCS#8 PEM. Write it to a file only the auth
    /// service can read.
    pub fn generate_pkcs8_pem() -> Result<String, KeyError> {
        let der = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| KeyError("key generation failed".into()))?;
        Ok(pem_encode("PRIVATE KEY", der.as_ref()))
    }

    /// Load a key from PKCS#8 PEM text under key id `kid`.
    pub fn from_pkcs8_pem(kid: &str, pem: &str) -> Result<Self, KeyError> {
        if !is_valid_key_id(kid) {
            return Err(KeyError(
                "key id must be 1-32 chars of a-z, 0-9 or -".into(),
            ));
        }
        let der = pem_decode("PRIVATE KEY", pem)?;
        let pair = Ed25519KeyPair::from_pkcs8_maybe_unchecked(&der)
            .map_err(|_| KeyError("not an Ed25519 PKCS#8 private key".into()))?;
        Ok(Self {
            kid: kid.into(),
            pair,
        })
    }

    #[must_use]
    pub fn key_id(&self) -> &str {
        &self.kid
    }

    /// `kid:base64url(public key)`, the entry channel servers configure.
    #[must_use]
    pub fn public_entry(&self) -> String {
        format!(
            "{}:{}",
            self.kid,
            URL_SAFE_NO_PAD.encode(self.pair.public_key().as_ref())
        )
    }

    /// Sign session claims into token text.
    pub fn sign_session(&self, claims: &SessionClaims) -> Result<String, KeyError> {
        let json = serde_json::to_vec(claims).map_err(|err| KeyError(err.to_string()))?;
        Ok(self.sign_raw(&json))
    }

    /// Sign channel ticket claims into ticket text (World Director only).
    pub fn sign_ticket(&self, claims: &ChannelTicketClaims) -> Result<String, KeyError> {
        let json = serde_json::to_vec(claims).map_err(|err| KeyError(err.to_string()))?;
        Ok(self.sign_raw(&json))
    }

    /// Sign a Lobby admission request. The Lobby key signs only this statement.
    pub fn sign_admission_request(
        &self,
        claims: &AdmissionRequestClaims,
    ) -> Result<String, KeyError> {
        let json = serde_json::to_vec(claims).map_err(|err| KeyError(err.to_string()))?;
        Ok(self.sign_raw(&json))
    }

    /// Sign an admission ticket. The World Director key signs only this ticket.
    pub fn sign_admission_ticket(
        &self,
        claims: &AdmissionTicketClaims,
    ) -> Result<String, KeyError> {
        let json = serde_json::to_vec(claims).map_err(|err| KeyError(err.to_string()))?;
        Ok(self.sign_raw(&json))
    }

    /// Sign arbitrary claim bytes. Public for tests that need a validly
    /// signed but otherwise wrong token.
    #[must_use]
    pub fn sign_raw(&self, claims_json: &[u8]) -> String {
        let signed = format!(
            "{TOKEN_PREFIX}.{}.{}",
            self.kid,
            URL_SAFE_NO_PAD.encode(claims_json)
        );
        let signature = self.pair.sign(signed.as_bytes());
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
    }
}

/// Public keys a verifier trusts, by key id, and the one audience it
/// accepts.
#[derive(Clone)]
pub struct VerifyingKeys {
    keys: Vec<(String, UnparsedPublicKey<Vec<u8>>)>,
    audience: String,
}

impl fmt::Debug for VerifyingKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifyingKeys")
            .field(
                "kids",
                &self.keys.iter().map(|(kid, _)| kid).collect::<Vec<_>>(),
            )
            .field("audience", &self.audience)
            .finish()
    }
}

impl VerifyingKeys {
    /// Parse `kid:base64url,kid:base64url` for tokens of deployment
    /// `audience`. Whitespace around entries is ignored. Duplicate key ids,
    /// empty lists and invalid audiences are refused.
    pub fn parse_list(list: &str, audience: &str) -> Result<Self, KeyError> {
        if !is_valid_audience(audience) {
            return Err(KeyError(
                "audience must be 1-64 ASCII letters, digits, dots, underscores or hyphens".into(),
            ));
        }
        let mut keys = Self {
            keys: Vec::new(),
            audience: audience.into(),
        };
        for entry in list.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            let (kid, encoded) = entry
                .split_once(':')
                .ok_or_else(|| KeyError("public key entry must be kid:base64url".into()))?;
            keys.add(kid, encoded)?;
        }
        if keys.keys.is_empty() {
            return Err(KeyError("public key list is empty".into()));
        }
        Ok(keys)
    }

    /// Add one key. `encoded` is unpadded base64url of the 32-byte key.
    pub fn add(&mut self, kid: &str, encoded: &str) -> Result<(), KeyError> {
        if !is_valid_key_id(kid) {
            return Err(KeyError(
                "key id must be 1-32 chars of a-z, 0-9 or -".into(),
            ));
        }
        if self.keys.iter().any(|(existing, _)| existing == kid) {
            return Err(KeyError(format!("duplicate key id {kid}")));
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded.trim())
            .map_err(|_| KeyError("public key is not base64url".into()))?;
        if bytes.len() != PUBLIC_KEY_BYTES {
            return Err(KeyError("public key must be 32 bytes".into()));
        }
        self.keys
            .push((kid.into(), UnparsedPublicKey::new(&ED25519, bytes)));
        Ok(())
    }

    /// Trust the public half of `key`.
    pub fn add_signing_key(&mut self, key: &SigningKey) -> Result<(), KeyError> {
        let entry = key.public_entry();
        let (kid, encoded) = entry.split_once(':').expect("public_entry has a colon");
        self.add(kid, encoded)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The deployment whose tokens this verifier accepts.
    #[must_use]
    pub fn audience(&self) -> &str {
        &self.audience
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Verify a session token at `now` (Unix seconds).
    pub fn verify_session(&self, token: &[u8], now: u64) -> Result<SessionClaims, TokenError> {
        let json = self.verify_signature(token)?;
        let claims: SessionClaims =
            serde_json::from_slice(&json).map_err(|_| TokenError::InvalidClaims)?;
        if claims.typ != TYP_SESSION {
            return Err(TokenError::WrongType);
        }
        claims.validate_fields()?;
        if claims.aud != self.audience {
            return Err(TokenError::WrongAudience);
        }
        check_times(claims.iat, claims.exp, now)?;
        Ok(claims)
    }

    /// Verify a channel ticket at `now` (Unix seconds). The caller still
    /// checks `ch` against its own channel id.
    pub fn verify_ticket(&self, token: &[u8], now: u64) -> Result<ChannelTicketClaims, TokenError> {
        let json = self.verify_signature(token)?;
        let claims: ChannelTicketClaims =
            serde_json::from_slice(&json).map_err(|_| TokenError::InvalidClaims)?;
        if claims.typ != TYP_CHANNEL_TICKET {
            return Err(TokenError::WrongType);
        }
        claims.validate_fields()?;
        if claims.aud != self.audience {
            return Err(TokenError::WrongAudience);
        }
        check_times(claims.iat, claims.exp, now)?;
        Ok(claims)
    }

    /// Verify a Lobby admission request. Does not accept a channel ticket.
    pub fn verify_admission_request(
        &self,
        token: &[u8],
        now: u64,
    ) -> Result<AdmissionRequestClaims, TokenError> {
        let json = self.verify_signature(token)?;
        let claims: AdmissionRequestClaims =
            serde_json::from_slice(&json).map_err(|_| TokenError::InvalidClaims)?;
        if claims.typ != TYP_ADMISSION_REQUEST {
            return Err(TokenError::WrongType);
        }
        claims.validate_fields()?;
        if claims.aud != self.audience {
            return Err(TokenError::WrongAudience);
        }
        check_times(claims.iat, claims.exp, now)?;
        Ok(claims)
    }

    /// Verify an admission ticket. Does not accept a channel ticket.
    pub fn verify_admission_ticket(
        &self,
        token: &[u8],
        now: u64,
    ) -> Result<AdmissionTicketClaims, TokenError> {
        let json = self.verify_signature(token)?;
        let claims: AdmissionTicketClaims =
            serde_json::from_slice(&json).map_err(|_| TokenError::InvalidClaims)?;
        if claims.typ != TYP_ADMISSION_TICKET {
            return Err(TokenError::WrongType);
        }
        claims.validate_fields()?;
        if claims.aud != self.audience {
            return Err(TokenError::WrongAudience);
        }
        check_times(claims.iat, claims.exp, now)?;
        Ok(claims)
    }

    /// Shape, key id and signature. Returns the decoded claims bytes.
    fn verify_signature(&self, token: &[u8]) -> Result<Vec<u8>, TokenError> {
        if token.is_empty() || token.len() > MAX_TOKEN_BYTES || !token.is_ascii() {
            return Err(TokenError::Malformed);
        }
        let text = std::str::from_utf8(token).map_err(|_| TokenError::Malformed)?;
        let mut parts = text.split('.');
        let (Some(prefix), Some(kid), Some(claims), Some(signature), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Err(TokenError::Malformed);
        };
        if prefix != TOKEN_PREFIX || !is_valid_key_id(kid) || claims.is_empty() {
            return Err(TokenError::Malformed);
        }
        let signature = URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|_| TokenError::Malformed)?;
        if signature.len() != SIGNATURE_BYTES {
            return Err(TokenError::Malformed);
        }
        let key = self
            .keys
            .iter()
            .find(|(id, _)| id == kid)
            .map(|(_, key)| key)
            .ok_or(TokenError::UnknownKey)?;
        let signed_len = text.len() - signature_text_len(text);
        key.verify(&token[..signed_len], &signature)
            .map_err(|_| TokenError::BadSignature)?;
        let json = URL_SAFE_NO_PAD
            .decode(claims)
            .map_err(|_| TokenError::Malformed)?;
        if json.len() > MAX_CLAIMS_BYTES {
            return Err(TokenError::Malformed);
        }
        Ok(json)
    }
}

/// Length of `.<signature>` at the end of `text` (which has a last dot).
fn signature_text_len(text: &str) -> usize {
    text.len() - text.rfind('.').unwrap_or(text.len())
}

fn check_times(iat: u64, exp: u64, now: u64) -> Result<(), TokenError> {
    if exp <= iat {
        return Err(TokenError::InvalidClaims);
    }
    if exp - iat > MAX_TOKEN_LIFETIME_SECS {
        return Err(TokenError::LifetimeTooLong);
    }
    if iat > now.saturating_add(CLOCK_SKEW_SECS) {
        return Err(TokenError::NotYetValid);
    }
    if now > exp.saturating_add(CLOCK_SKEW_SECS) {
        return Err(TokenError::Expired);
    }
    Ok(())
}

/// Unix seconds from the system clock. Callers that need a test clock pass
/// their own `now` to [`VerifyingKeys::verify_session`].
#[must_use]
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn pem_encode(label: &str, der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in body.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ascii"));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

fn pem_decode(label: &str, pem: &str) -> Result<Vec<u8>, KeyError> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let mut lines = pem.lines().map(str::trim).filter(|line| !line.is_empty());
    if lines.next() != Some(begin.as_str()) {
        return Err(KeyError(format!("expected a PEM {label}")));
    }
    let mut body = String::new();
    let mut ended = false;
    for line in lines {
        if line == end {
            ended = true;
            break;
        }
        body.push_str(line);
    }
    if !ended {
        return Err(KeyError(format!("PEM {label} has no end line")));
    }
    STANDARD
        .decode(body)
        .map_err(|_| KeyError("PEM body is not base64".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;
    const AUD: &str = "world-1";

    fn key(kid: &str) -> SigningKey {
        SigningKey::from_pkcs8_pem(kid, &SigningKey::generate_pkcs8_pem().unwrap()).unwrap()
    }

    fn claims(now: u64) -> SessionClaims {
        SessionClaims::new(42, "alice", &random_id_hex().unwrap(), AUD, now).unwrap()
    }

    fn keys_for(key: &SigningKey) -> VerifyingKeys {
        VerifyingKeys::parse_list(&key.public_entry(), AUD).unwrap()
    }

    #[test]
    fn a_signed_session_token_verifies_and_round_trips_its_claims() {
        let key = key("k1");
        let claims = claims(NOW);
        let token = key.sign_session(&claims).unwrap();
        assert!(token.starts_with("pgt1.k1."));
        assert!(token.len() < 400, "token is {} bytes", token.len());
        let verified = keys_for(&key)
            .verify_session(token.as_bytes(), NOW)
            .unwrap();
        assert_eq!(verified, claims);
    }

    #[test]
    fn every_single_byte_change_is_refused() {
        let key = key("k1");
        let token = key.sign_session(&claims(NOW)).unwrap();
        let keys = keys_for(&key);
        let bytes = token.as_bytes();
        for index in 0..bytes.len() {
            for replacement in *b"Ab0.-_" {
                if bytes[index] == replacement {
                    continue;
                }
                let mut changed = bytes.to_vec();
                changed[index] = replacement;
                assert!(
                    keys.verify_session(&changed, NOW).is_err(),
                    "byte {index} -> {} accepted",
                    replacement as char
                );
            }
        }
    }

    #[test]
    fn claims_re_signed_by_another_key_with_the_same_kid_are_refused() {
        let real = key("k1");
        let forger = key("k1");
        let token = forger.sign_session(&claims(NOW)).unwrap();
        assert_eq!(
            keys_for(&real).verify_session(token.as_bytes(), NOW),
            Err(TokenError::BadSignature)
        );
    }

    #[test]
    fn an_unknown_key_id_is_refused_and_rotation_accepts_both_keys() {
        let old = key("k1");
        let new = key("k2");
        let token = new.sign_session(&claims(NOW)).unwrap();
        assert_eq!(
            keys_for(&old).verify_session(token.as_bytes(), NOW),
            Err(TokenError::UnknownKey)
        );
        let both = VerifyingKeys::parse_list(
            &format!("{} , {}", old.public_entry(), new.public_entry()),
            AUD,
        )
        .unwrap();
        assert!(both.verify_session(token.as_bytes(), NOW).is_ok());
        let old_token = old.sign_session(&claims(NOW)).unwrap();
        assert!(both.verify_session(old_token.as_bytes(), NOW).is_ok());
    }

    #[test]
    fn expiry_and_issue_time_honour_the_clock_skew() {
        let key = key("k1");
        let keys = keys_for(&key);
        let token = key.sign_session(&claims(NOW)).unwrap();
        let exp = NOW + SESSION_TOKEN_TTL_SECS;
        assert!(keys.verify_session(token.as_bytes(), exp).is_ok());
        assert!(
            keys.verify_session(token.as_bytes(), exp + CLOCK_SKEW_SECS)
                .is_ok()
        );
        assert_eq!(
            keys.verify_session(token.as_bytes(), exp + CLOCK_SKEW_SECS + 1),
            Err(TokenError::Expired)
        );
        assert!(
            keys.verify_session(token.as_bytes(), NOW - CLOCK_SKEW_SECS)
                .is_ok()
        );
        assert_eq!(
            keys.verify_session(token.as_bytes(), NOW - CLOCK_SKEW_SECS - 1),
            Err(TokenError::NotYetValid)
        );
    }

    #[test]
    fn a_validly_signed_token_with_a_long_lifetime_or_wrong_type_is_refused() {
        let key = key("k1");
        let keys = keys_for(&key);
        let mut long = claims(NOW);
        long.exp = NOW + MAX_TOKEN_LIFETIME_SECS + 1;
        let token = key.sign_session(&long).unwrap();
        assert_eq!(
            keys.verify_session(token.as_bytes(), NOW),
            Err(TokenError::LifetimeTooLong)
        );
        let mut ticket = claims(NOW);
        ticket.typ = "channel_ticket".into();
        let token = key.sign_session(&ticket).unwrap();
        assert_eq!(
            keys.verify_session(token.as_bytes(), NOW),
            Err(TokenError::WrongType)
        );
        let mut backwards = claims(NOW);
        backwards.exp = NOW;
        let token = key.sign_session(&backwards).unwrap();
        assert_eq!(
            keys.verify_session(token.as_bytes(), NOW),
            Err(TokenError::InvalidClaims)
        );
    }

    #[test]
    fn a_token_for_another_deployment_is_refused() {
        let key = key("k1");
        let mut other = claims(NOW);
        other.aud = "world-2".into();
        let token = key.sign_session(&other).unwrap();
        assert_eq!(
            keys_for(&key).verify_session(token.as_bytes(), NOW),
            Err(TokenError::WrongAudience)
        );
        let same_key_other_world =
            VerifyingKeys::parse_list(&key.public_entry(), "world-2").unwrap();
        let ours = key.sign_session(&claims(NOW)).unwrap();
        assert_eq!(
            same_key_other_world.verify_session(ours.as_bytes(), NOW),
            Err(TokenError::WrongAudience)
        );
        assert!(
            same_key_other_world
                .verify_session(token.as_bytes(), NOW)
                .is_ok()
        );
        // A token without `aud` (the format before the review fix) is refused.
        let mut value = serde_json::to_value(claims(NOW)).unwrap();
        value.as_object_mut().unwrap().remove("aud");
        let legacy = key.sign_raw(&serde_json::to_vec(&value).unwrap());
        assert_eq!(
            keys_for(&key).verify_session(legacy.as_bytes(), NOW),
            Err(TokenError::InvalidClaims)
        );
    }

    #[test]
    fn signed_claims_with_bad_fields_or_extra_fields_are_refused() {
        let key = key("k1");
        let keys = keys_for(&key);
        let good = claims(NOW);
        let cases: Vec<Vec<u8>> = vec![
            b"not json".to_vec(),
            b"{}".to_vec(),
            serde_json::to_vec(&SessionClaims {
                sub: 0,
                ..good.clone()
            })
            .unwrap(),
            serde_json::to_vec(&SessionClaims {
                aud: String::new(),
                ..good.clone()
            })
            .unwrap(),
            serde_json::to_vec(&SessionClaims {
                aud: "a".repeat(MAX_AUDIENCE_BYTES + 1),
                ..good.clone()
            })
            .unwrap(),
            serde_json::to_vec(&SessionClaims {
                login: "Bad Name".into(),
                ..good.clone()
            })
            .unwrap(),
            serde_json::to_vec(&SessionClaims {
                sid: "short".into(),
                ..good.clone()
            })
            .unwrap(),
            serde_json::to_vec(&SessionClaims {
                jti: "G".repeat(32),
                ..good.clone()
            })
            .unwrap(),
            {
                let mut value = serde_json::to_value(&good).unwrap();
                value["admin"] = serde_json::Value::Bool(true);
                serde_json::to_vec(&value).unwrap()
            },
            vec![b'x'; MAX_CLAIMS_BYTES + 1],
        ];
        for json in cases {
            let token = key.sign_raw(&json);
            assert!(
                keys.verify_session(token.as_bytes(), NOW).is_err(),
                "accepted {}",
                String::from_utf8_lossy(&json)
            );
        }
    }

    #[test]
    fn shapes_and_sizes_are_refused_before_any_key_lookup() {
        let key = key("k1");
        let keys = keys_for(&key);
        let token = key.sign_session(&claims(NOW)).unwrap();
        let cases: Vec<Vec<u8>> = vec![
            Vec::new(),
            vec![b'a'; MAX_TOKEN_BYTES + 1],
            token.replacen("pgt1", "pgt2", 1).into_bytes(),
            format!("{token}.extra").into_bytes(),
            token.rsplit_once('.').unwrap().0.as_bytes().to_vec(),
            token.replacen(".k1.", ".K1.", 1).into_bytes(),
            {
                let mut bytes = token.clone().into_bytes();
                bytes[10] = 0xC3;
                bytes
            },
        ];
        for case in cases {
            assert_eq!(
                keys.verify_session(&case, NOW),
                Err(TokenError::Malformed),
                "{}",
                String::from_utf8_lossy(&case)
            );
        }
    }

    #[test]
    fn random_bytes_never_panic_and_never_verify() {
        let key = key("k1");
        let keys = keys_for(&key);
        let token = key.sign_session(&claims(NOW)).unwrap().into_bytes();
        // SplitMix64: a fixed seed keeps the run reproducible.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = || {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        for _ in 0..20_000 {
            let mut bytes = if next() % 2 == 0 {
                token.clone()
            } else {
                let len = (next() % 600) as usize;
                (0..len).map(|_| next() as u8).collect()
            };
            if !bytes.is_empty() {
                let flips = 1 + next() % 4;
                for _ in 0..flips {
                    let index = (next() % bytes.len() as u64) as usize;
                    bytes[index] = next() as u8;
                }
            }
            if bytes == token {
                continue;
            }
            assert!(keys.verify_session(&bytes, NOW).is_err());
        }
    }

    #[test]
    fn key_lists_and_pem_are_validated() {
        assert!(VerifyingKeys::parse_list("", AUD).is_err());
        assert!(VerifyingKeys::parse_list("nocolon", AUD).is_err());
        assert!(VerifyingKeys::parse_list("BAD:AAAA", AUD).is_err());
        assert!(VerifyingKeys::parse_list("k1:!!!", AUD).is_err());
        assert!(VerifyingKeys::parse_list("k1:AAAA", AUD).is_err());
        let key = key("k1");
        let dup = format!("{0},{0}", key.public_entry());
        assert!(VerifyingKeys::parse_list(&dup, AUD).is_err());
        for bad in ["", "has space", "x/y", &"a".repeat(MAX_AUDIENCE_BYTES + 1)] {
            assert!(VerifyingKeys::parse_list(&key.public_entry(), bad).is_err());
            assert!(SessionClaims::new(1, "alice", &random_id_hex().unwrap(), bad, NOW).is_err());
        }
        let keys = VerifyingKeys::parse_list(&key.public_entry(), AUD).unwrap();
        assert_eq!(keys.audience(), AUD);
        assert!(format!("{keys:?}").contains("k1"));
        assert!(SigningKey::from_pkcs8_pem("k1", "garbage").is_err());
        assert!(
            SigningKey::from_pkcs8_pem("Bad Kid", &SigningKey::generate_pkcs8_pem().unwrap())
                .is_err()
        );
        let pem = SigningKey::generate_pkcs8_pem().unwrap();
        let truncated = pem.lines().take(2).collect::<Vec<_>>().join("\n");
        assert!(SigningKey::from_pkcs8_pem("k1", &truncated).is_err());
        assert!(format!("{key:?}").contains("k1"));
        assert!(!format!("{key:?}").contains("PRIVATE"));
    }

    #[test]
    fn random_ids_are_hex_and_distinct() {
        let a = random_id_hex().unwrap();
        let b = random_id_hex().unwrap();
        assert!(is_random_id_hex(&a) && is_random_id_hex(&b));
        assert_ne!(a, b);
        assert_eq!(hex(&[0x00, 0xab, 0xff]), "00abff");
    }

    fn ticket_grant(account_id: u64) -> ChannelTicketGrant {
        ChannelTicketGrant {
            account_id,
            login: "alice".into(),
            session_id: if account_id == 0 {
                String::new()
            } else {
                random_id_hex().unwrap()
            },
            character_id: 7,
            channel: 2,
            generation: 11,
        }
    }

    #[test]
    fn a_channel_ticket_round_trips_and_is_not_a_session_token() {
        let key = key("d1");
        let keys = keys_for(&key);
        for account in [0, 42] {
            let claims = ChannelTicketClaims::new(&ticket_grant(account), AUD, NOW).unwrap();
            assert_eq!(claims.exp - claims.iat, CHANNEL_TICKET_TTL_SECS);
            assert_eq!(claims.is_development(), account == 0);
            let ticket = key.sign_ticket(&claims).unwrap();
            assert!(ticket.len() < MAX_TOKEN_BYTES);
            assert_eq!(keys.verify_ticket(ticket.as_bytes(), NOW).unwrap(), claims);
            assert_eq!(
                keys.verify_session(ticket.as_bytes(), NOW),
                Err(TokenError::InvalidClaims),
                "a ticket's claims do not parse as session claims"
            );
        }
        let session = key.sign_session(&claims(NOW)).unwrap();
        assert_eq!(
            keys.verify_ticket(session.as_bytes(), NOW),
            Err(TokenError::InvalidClaims)
        );
    }

    #[test]
    fn a_ticket_is_refused_when_expired_foreign_or_from_another_key() {
        let key = key("d1");
        let claims = ChannelTicketClaims::new(&ticket_grant(42), AUD, NOW).unwrap();
        let ticket = key.sign_ticket(&claims).unwrap();
        let keys = keys_for(&key);
        let late = NOW + CHANNEL_TICKET_TTL_SECS + CLOCK_SKEW_SECS + 1;
        assert_eq!(
            keys.verify_ticket(ticket.as_bytes(), late),
            Err(TokenError::Expired)
        );
        let other_world = VerifyingKeys::parse_list(&key.public_entry(), "world-2").unwrap();
        assert_eq!(
            other_world.verify_ticket(ticket.as_bytes(), NOW),
            Err(TokenError::WrongAudience)
        );
        let auth_key = key_with_same_kid("d1");
        assert_eq!(
            keys_for(&auth_key).verify_ticket(ticket.as_bytes(), NOW),
            Err(TokenError::BadSignature)
        );
    }

    fn key_with_same_kid(kid: &str) -> SigningKey {
        key(kid)
    }

    #[test]
    fn ticket_fields_are_validated_after_the_signature() {
        let key = key("d1");
        let keys = keys_for(&key);
        let good = ChannelTicketClaims::new(&ticket_grant(42), AUD, NOW).unwrap();
        let mut cases = Vec::new();
        let mut no_session = good.clone();
        no_session.sid = String::new();
        cases.push(no_session);
        let mut dev_with_session = good.clone();
        dev_with_session.sub = 0;
        cases.push(dev_with_session);
        for (field, value) in [("chr", 0u64), ("ch", 0), ("generation", 0)] {
            let mut bad = good.clone();
            match field {
                "chr" => bad.chr = value,
                "ch" => bad.ch = u32::try_from(value).unwrap(),
                _ => bad.generation = value,
            }
            cases.push(bad);
        }
        let mut bad_login = good.clone();
        bad_login.login = "no spaces allowed".into();
        cases.push(bad_login);
        for bad in cases {
            let ticket = key.sign_raw(&serde_json::to_vec(&bad).unwrap());
            assert_eq!(
                keys.verify_ticket(ticket.as_bytes(), NOW),
                Err(TokenError::InvalidClaims),
                "{bad:?}"
            );
        }
        assert!(
            ChannelTicketClaims::new(
                &ChannelTicketGrant {
                    channel: 0,
                    ..ticket_grant(42)
                },
                AUD,
                NOW
            )
            .is_err()
        );
    }

    #[test]
    fn an_admission_ticket_is_not_a_channel_ticket_or_a_lobby_request() {
        let lobby = key("l1");
        let director = key("d1");
        let lobby_keys = keys_for(&lobby);
        let director_keys = keys_for(&director);
        let request = AdmissionRequestClaims::new(
            &AdmissionRequestGrant {
                account_id: 0,
                login: "dev.ada".into(),
                session_id: "ab".repeat(16),
                character_id: 7,
                channel: 1,
                channel_generation: 4,
            },
            AUD,
            NOW,
        )
        .unwrap();
        let statement = lobby.sign_admission_request(&request).unwrap();
        let verified = lobby_keys
            .verify_admission_request(statement.as_bytes(), NOW)
            .unwrap();
        assert_eq!(verified.cgen, 4);
        assert_eq!(
            director_keys.verify_admission_request(statement.as_bytes(), NOW),
            Err(TokenError::UnknownKey)
        );
        assert_eq!(
            lobby_keys.verify_ticket(statement.as_bytes(), NOW),
            Err(TokenError::InvalidClaims)
        );
        let ticket_claims = AdmissionTicketClaims::issue(&verified, NOW).unwrap();
        let ticket = director.sign_admission_ticket(&ticket_claims).unwrap();
        let admitted = director_keys
            .verify_admission_ticket(ticket.as_bytes(), NOW)
            .unwrap();
        assert_eq!(admitted.chr, 7);
        assert_eq!(admitted.sid, request.sid);
        assert_ne!(admitted.jti, request.nonce);
        assert_eq!(
            lobby_keys.verify_admission_ticket(ticket.as_bytes(), NOW),
            Err(TokenError::UnknownKey)
        );
        assert_eq!(
            director_keys.verify_ticket(ticket.as_bytes(), NOW),
            Err(TokenError::InvalidClaims)
        );
    }
}
