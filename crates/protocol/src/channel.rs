//! Player channel change (protocol v37, ADR-0081) and directory (v39).
//!
//! A channel is one server process. `ChangeChannel` asks the current channel
//! to move the player; the reply is either `TransferTo` (reconnect to the
//! target with the ticket as the `Hello` credential) or
//! `ChangeChannelRejected`. No gameplay or persistence state crosses this
//! boundary; the ticket is opaque to the client.
use crate::message::{read_bounded_string, read_u32, write_bounded_string};
use crate::{CodecError, MAX_LABEL_BYTES};

pub(crate) const TAG_CHANGE_CHANNEL: u8 = 50;
pub(crate) const TAG_TRANSFER_TO: u8 = 51;
pub(crate) const TAG_CHANGE_CHANNEL_REJECTED: u8 = 52;
pub(crate) const TAG_LIST_CHANNELS: u8 = 53;
pub(crate) const TAG_CHANNEL_DIRECTORY: u8 = 54;

/// Max channel rows on a directory message.
pub const MAX_CHANNEL_DIRECTORY_ROWS: usize = 32;

/// Highest player channel id. Channel ids are 1-based.
pub const MAX_CHANNEL_ID: u32 = 99;
/// Largest channel ticket on the wire. Matches the session token limit.
pub const MAX_TRANSFER_TICKET_BYTES: usize = crate::MAX_SESSION_TOKEN_BYTES;

/// True for a player channel id the wire accepts (1..=[`MAX_CHANNEL_ID`]).
#[must_use]
pub const fn channel_id_valid(channel: u32) -> bool {
    channel >= 1 && channel <= MAX_CHANNEL_ID
}

/// Client request to move to another channel. Wire: tag, `u32` LE channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChangeChannel {
    pub channel: u32,
}

/// Server answer: reconnect to `address` (TLS name `server_name`) and send
/// `ticket` as the `Hello` credential. The current connection closes after
/// this message.
///
/// Wire: tag, `u32` LE channel, bounded string address, bounded string
/// server name, `u16` LE ticket length (1..=[`MAX_TRANSFER_TICKET_BYTES`]),
/// ASCII ticket bytes.
#[derive(Clone, Eq, PartialEq)]
pub struct TransferTo {
    pub channel: u32,
    pub address: String,
    pub server_name: String,
    pub ticket: Vec<u8>,
}

/// A ticket is a bearer credential and is never printed.
impl std::fmt::Debug for TransferTo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransferTo")
            .field("channel", &self.channel)
            .field("address", &self.address)
            .field("server_name", &self.server_name)
            .field("ticket", &format_args!("<{} bytes>", self.ticket.len()))
            .finish()
    }
}

/// Why a channel change was refused. The player stays where they are.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ChangeChannelRejection {
    /// Too soon after entering or after the last attempt.
    Cooldown = 1,
    /// The player is already on that channel.
    SameChannel = 2,
    /// No such channel.
    UnknownChannel = 3,
    /// The channel is not running.
    ChannelDown = 4,
    /// The channel is at its player cap.
    ChannelFull = 5,
    /// The character is busy (dead, in a dialogue, a durable action pending,
    /// or a private instance).
    Busy = 6,
    /// The World Director could not be reached.
    DirectorUnavailable = 7,
    /// The character could not be saved; nothing moved.
    StorageFailure = 8,
    /// Channel change is not available on this server.
    Unavailable = 9,
}

impl ChangeChannelRejection {
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Cooldown),
            2 => Some(Self::SameChannel),
            3 => Some(Self::UnknownChannel),
            4 => Some(Self::ChannelDown),
            5 => Some(Self::ChannelFull),
            6 => Some(Self::Busy),
            7 => Some(Self::DirectorUnavailable),
            8 => Some(Self::StorageFailure),
            9 => Some(Self::Unavailable),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cooldown => "cooldown",
            Self::SameChannel => "same channel",
            Self::UnknownChannel => "unknown channel",
            Self::ChannelDown => "channel down",
            Self::ChannelFull => "channel full",
            Self::Busy => "busy",
            Self::DirectorUnavailable => "director unavailable",
            Self::StorageFailure => "storage failure",
            Self::Unavailable => "unavailable",
        }
    }
}

pub(crate) fn encode_change_channel(request: ChangeChannel) -> Result<Vec<u8>, CodecError> {
    if request.channel > MAX_CHANNEL_ID {
        return Err(CodecError::InvalidValue);
    }
    let mut out = Vec::with_capacity(5);
    out.push(TAG_CHANGE_CHANNEL);
    out.extend_from_slice(&request.channel.to_le_bytes());
    Ok(out)
}

pub(crate) fn decode_change_channel(rest: &[u8]) -> Result<ChangeChannel, CodecError> {
    let (channel, rest) = read_u32(rest)?;
    if !rest.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    if channel > MAX_CHANNEL_ID {
        return Err(CodecError::InvalidValue);
    }
    Ok(ChangeChannel { channel })
}

fn transfer_fields_valid(transfer: &TransferTo) -> bool {
    channel_id_valid(transfer.channel)
        && !transfer.address.is_empty()
        && transfer.address.len() <= MAX_LABEL_BYTES
        && !transfer.server_name.is_empty()
        && transfer.server_name.len() <= MAX_LABEL_BYTES
        && !transfer.ticket.is_empty()
        && transfer.ticket.len() <= MAX_TRANSFER_TICKET_BYTES
        && transfer.ticket.is_ascii()
}

pub(crate) fn encode_transfer_to(transfer: &TransferTo) -> Result<Vec<u8>, CodecError> {
    if !transfer_fields_valid(transfer) {
        return Err(CodecError::InvalidValue);
    }
    let len = u16::try_from(transfer.ticket.len()).map_err(|_| CodecError::InvalidValue)?;
    let mut out = Vec::with_capacity(
        1 + 4 + 2 + transfer.address.len() + transfer.server_name.len() + 2 + transfer.ticket.len(),
    );
    out.push(TAG_TRANSFER_TO);
    out.extend_from_slice(&transfer.channel.to_le_bytes());
    write_bounded_string(&mut out, &transfer.address)?;
    write_bounded_string(&mut out, &transfer.server_name)?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&transfer.ticket);
    Ok(out)
}

pub(crate) fn decode_transfer_to(rest: &[u8]) -> Result<TransferTo, CodecError> {
    let (channel, rest) = read_u32(rest)?;
    let (address, rest) = read_bounded_string(rest)?;
    let (server_name, rest) = read_bounded_string(rest)?;
    if rest.len() < 2 {
        return Err(CodecError::Truncated);
    }
    let len = usize::from(u16::from_le_bytes([rest[0], rest[1]]));
    let rest = &rest[2..];
    if len == 0 || len > MAX_TRANSFER_TICKET_BYTES {
        return Err(CodecError::InvalidValue);
    }
    if rest.len() < len {
        return Err(CodecError::Truncated);
    }
    if rest.len() > len {
        return Err(CodecError::TrailingBytes);
    }
    let transfer = TransferTo {
        channel,
        address,
        server_name,
        ticket: rest.to_vec(),
    };
    if !transfer_fields_valid(&transfer) {
        return Err(CodecError::InvalidValue);
    }
    Ok(transfer)
}

pub(crate) fn decode_rejection(rest: &[u8]) -> Result<ChangeChannelRejection, CodecError> {
    if rest.len() != 1 {
        return Err(CodecError::InvalidValue);
    }
    ChangeChannelRejection::from_u8(rest[0]).ok_or(CodecError::UnknownDiscriminant(rest[0]))
}


/// Client asks for the current channel directory (empty body).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ListChannels;

/// Whether the directory payload is usable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ChannelDirectoryAvailability {
    /// Rows are authoritative for this moment.
    Ok = 0,
    /// The directory source could not be read.
    Unavailable = 1,
    /// Cached rows may be older than the refresh interval.
    Stale = 2,
}

impl ChannelDirectoryAvailability {
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Ok),
            1 => Some(Self::Unavailable),
            2 => Some(Self::Stale),
            _ => None,
        }
    }
}

/// Player-facing channel status for a directory row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ChannelDirectoryRowStatus {
    Up = 0,
    Full = 1,
    Down = 2,
}

impl ChannelDirectoryRowStatus {
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Up),
            1 => Some(Self::Full),
            2 => Some(Self::Down),
            _ => None,
        }
    }
}

/// One public channel row. No address or credentials.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelDirectoryRow {
    pub id: u32,
    pub name: String,
    pub players: u32,
    pub capacity: u32,
    pub status: ChannelDirectoryRowStatus,
}

/// Server channel directory for the authenticated client (protocol v39).
///
/// `current_channel` is 0 when membership is unknown.
/// Wire: tag, availability u8, current u32 LE, row count u16 LE, then
/// rows of id, name, players, capacity, and status.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelDirectory {
    pub availability: ChannelDirectoryAvailability,
    pub current_channel: u32,
    pub channels: Vec<ChannelDirectoryRow>,
}

pub(crate) fn encode_list_channels() -> Result<Vec<u8>, CodecError> {
    Ok(vec![TAG_LIST_CHANNELS])
}

pub(crate) fn decode_list_channels(rest: &[u8]) -> Result<ListChannels, CodecError> {
    if !rest.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    Ok(ListChannels)
}

fn directory_valid(dir: &ChannelDirectory) -> bool {
    if dir.channels.len() > MAX_CHANNEL_DIRECTORY_ROWS {
        return false;
    }
    if dir.current_channel != 0 && !channel_id_valid(dir.current_channel) {
        return false;
    }
    let mut seen = std::collections::BTreeSet::new();
    for row in &dir.channels {
        if !channel_id_valid(row.id)
            || row.name.is_empty()
            || row.name.len() > MAX_LABEL_BYTES
            || !seen.insert(row.id)
        {
            return false;
        }
    }
    true
}

pub(crate) fn encode_channel_directory(dir: &ChannelDirectory) -> Result<Vec<u8>, CodecError> {
    if !directory_valid(dir) {
        return Err(CodecError::InvalidValue);
    }
    let count = u16::try_from(dir.channels.len()).map_err(|_| CodecError::InvalidValue)?;
    let mut out = Vec::with_capacity(1 + 1 + 4 + 2 + dir.channels.len() * 16);
    out.push(TAG_CHANNEL_DIRECTORY);
    out.push(dir.availability as u8);
    out.extend_from_slice(&dir.current_channel.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    for row in &dir.channels {
        out.extend_from_slice(&row.id.to_le_bytes());
        write_bounded_string(&mut out, &row.name)?;
        out.extend_from_slice(&row.players.to_le_bytes());
        out.extend_from_slice(&row.capacity.to_le_bytes());
        out.push(row.status as u8);
    }
    Ok(out)
}

pub(crate) fn decode_channel_directory(rest: &[u8]) -> Result<ChannelDirectory, CodecError> {
    if rest.len() < 1 + 4 + 2 {
        return Err(CodecError::Truncated);
    }
    let availability = ChannelDirectoryAvailability::from_u8(rest[0])
        .ok_or(CodecError::UnknownDiscriminant(rest[0]))?;
    let (current_channel, rest) = read_u32(&rest[1..])?;
    if rest.len() < 2 {
        return Err(CodecError::Truncated);
    }
    let count = usize::from(u16::from_le_bytes([rest[0], rest[1]]));
    let mut rest = &rest[2..];
    if count > MAX_CHANNEL_DIRECTORY_ROWS {
        return Err(CodecError::InvalidValue);
    }
    let mut channels = Vec::with_capacity(count);
    for _ in 0..count {
        let (id, next) = read_u32(rest)?;
        let (name, next) = read_bounded_string(next)?;
        let (players, next) = read_u32(next)?;
        let (capacity, next) = read_u32(next)?;
        if next.is_empty() {
            return Err(CodecError::Truncated);
        }
        let status = ChannelDirectoryRowStatus::from_u8(next[0])
            .ok_or(CodecError::UnknownDiscriminant(next[0]))?;
        rest = &next[1..];
        channels.push(ChannelDirectoryRow {
            id,
            name,
            players,
            capacity,
            status,
        });
    }
    if !rest.is_empty() {
        return Err(CodecError::TrailingBytes);
    }
    let dir = ChannelDirectory {
        availability,
        current_channel,
        channels,
    };
    if !directory_valid(&dir) {
        return Err(CodecError::InvalidValue);
    }
    Ok(dir)
}

#[cfg(test)]
mod directory_tests {
    use super::*;
    use crate::message::{
        decode_client_control, decode_server_control, encode_server_control, ClientControl,
        ServerControl,
    };

    #[test]
    fn channel_directory_roundtrips_and_rejects_duplicates() {
        let dir = ChannelDirectory {
            availability: ChannelDirectoryAvailability::Ok,
            current_channel: 2,
            channels: vec![
                ChannelDirectoryRow {
                    id: 1,
                    name: "Channel 1".into(),
                    players: 2,
                    capacity: 200,
                    status: ChannelDirectoryRowStatus::Up,
                },
                ChannelDirectoryRow {
                    id: 2,
                    name: "Channel 2".into(),
                    players: 200,
                    capacity: 200,
                    status: ChannelDirectoryRowStatus::Full,
                },
            ],
        };
        let encoded = encode_channel_directory(&dir).unwrap();
        assert_eq!(encoded[0], TAG_CHANNEL_DIRECTORY);
        assert_eq!(decode_channel_directory(&encoded[1..]).unwrap(), dir);
        let control = ServerControl::ChannelDirectory(dir.clone());
        let bytes = encode_server_control(&control).unwrap();
        assert_eq!(decode_server_control(&bytes).unwrap(), control);
        let list = encode_list_channels().unwrap();
        assert_eq!(
            decode_client_control(&list).unwrap(),
            ClientControl::ListChannels(ListChannels)
        );
        let mut bad = dir;
        bad.channels.push(ChannelDirectoryRow {
            id: 1,
            name: "dup".into(),
            players: 0,
            capacity: 1,
            status: ChannelDirectoryRowStatus::Down,
        });
        assert!(encode_channel_directory(&bad).is_err());
    }
}
