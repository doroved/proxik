use bytes::{BufMut, Bytes, BytesMut};
use std::fmt;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const SOCKS_VERSION: u8 = 0x05;
pub const USERPASS_SUBNEG_VERSION: u8 = 0x01;

/// RFC 1928 Section 3 authentication methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AuthMethod {
    NoAuth = 0x00,
    UsernamePassword = 0x02,
    NoAcceptable = 0xFF,
}

/// RFC 1928 Section 4 commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Connect,
    Bind,
    UdpAssociate,
    Unsupported(u8),
}

impl From<u8> for Command {
    fn from(value: u8) -> Self {
        match value {
            0x01 => Self::Connect,
            0x02 => Self::Bind,
            0x03 => Self::UdpAssociate,
            other => Self::Unsupported(other),
        }
    }
}

/// RFC 1928 Section 6 reply codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
#[allow(dead_code)]
pub enum Reply {
    Succeeded = 0x00,
    GeneralFailure = 0x01,
    ConnectionNotAllowed = 0x02,
    NetworkUnreachable = 0x03,
    HostUnreachable = 0x04,
    ConnectionRefused = 0x05,
    TtlExpired = 0x06,
    CommandNotSupported = 0x07,
    AddressTypeNotSupported = 0x08,
}

impl Reply {
    pub fn from_io_error(err: &io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::ConnectionRefused => Self::ConnectionRefused,
            io::ErrorKind::NetworkUnreachable => Self::NetworkUnreachable,
            io::ErrorKind::HostUnreachable => Self::HostUnreachable,
            io::ErrorKind::TimedOut => Self::TtlExpired,
            io::ErrorKind::PermissionDenied => Self::ConnectionNotAllowed,
            _ => Self::GeneralFailure,
        }
    }
}

/// RFC 1928 Section 5 address representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    IPv4(SocketAddrV4),
    Domain(String, u16),
    IPv6(SocketAddrV6),
}

impl Address {
    pub fn unspecified() -> Self {
        Self::IPv4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))
    }

    pub async fn read_from<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Self> {
        let atyp = reader.read_u8().await?;
        match atyp {
            0x01 => {
                let mut octets = [0u8; 4];
                reader.read_exact(&mut octets).await?;
                let port = reader.read_u16().await?;
                Ok(Self::IPv4(SocketAddrV4::new(Ipv4Addr::from(octets), port)))
            }
            0x03 => {
                let len = reader.read_u8().await? as usize;
                let mut domain_bytes = vec![0u8; len];
                reader.read_exact(&mut domain_bytes).await?;
                let domain = String::from_utf8(domain_bytes).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "Invalid UTF-8 in domain name")
                })?;
                let port = reader.read_u16().await?;
                Ok(Self::Domain(domain, port))
            }
            0x04 => {
                let mut octets = [0u8; 16];
                reader.read_exact(&mut octets).await?;
                let port = reader.read_u16().await?;
                Ok(Self::IPv6(SocketAddrV6::new(
                    Ipv6Addr::from(octets),
                    port,
                    0,
                    0,
                )))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unsupported SOCKS5 address type: 0x{:02x}", atyp),
            )),
        }
    }

    pub fn parse_from_slice(buf: &[u8]) -> io::Result<(Self, usize)> {
        if buf.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Empty address buffer",
            ));
        }

        match buf[0] {
            0x01 => {
                if buf.len() < 1 + 4 + 2 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Truncated IPv4 address",
                    ));
                }
                let ip = Ipv4Addr::new(buf[1], buf[2], buf[3], buf[4]);
                let port = u16::from_be_bytes([buf[5], buf[6]]);
                Ok((Self::IPv4(SocketAddrV4::new(ip, port)), 7))
            }
            0x03 => {
                if buf.len() < 2 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Truncated domain length",
                    ));
                }
                let len = buf[1] as usize;
                let total = 2 + len + 2;
                if buf.len() < total {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Truncated domain address",
                    ));
                }
                let domain = std::str::from_utf8(&buf[2..2 + len])
                    .map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidData, "Invalid UTF-8 in domain name")
                    })?
                    .to_string();
                let port = u16::from_be_bytes([buf[2 + len], buf[2 + len + 1]]);
                Ok((Self::Domain(domain, port), total))
            }
            0x04 => {
                if buf.len() < 1 + 16 + 2 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Truncated IPv6 address",
                    ));
                }
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&buf[1..17]);
                let port = u16::from_be_bytes([buf[17], buf[18]]);
                Ok((
                    Self::IPv6(SocketAddrV6::new(Ipv6Addr::from(octets), port, 0, 0)),
                    19,
                ))
            }
            atyp => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unsupported SOCKS5 address type: 0x{:02x}", atyp),
            )),
        }
    }

    pub fn write_to_buf(&self, buf: &mut BytesMut) {
        match self {
            Self::IPv4(addr) => {
                buf.put_u8(0x01);
                buf.put_slice(&addr.ip().octets());
                buf.put_u16(addr.port());
            }
            Self::Domain(domain, port) => {
                let bytes = domain.as_bytes();
                let len = bytes.len().min(255);
                buf.put_u8(0x03);
                buf.put_u8(len as u8);
                buf.put_slice(&bytes[..len]);
                buf.put_u16(*port);
            }
            Self::IPv6(addr) => {
                buf.put_u8(0x04);
                buf.put_slice(&addr.ip().octets());
                buf.put_u16(addr.port());
            }
        }
    }
}

impl From<SocketAddr> for Address {
    fn from(addr: SocketAddr) -> Self {
        match addr {
            SocketAddr::V4(v4) => Self::IPv4(v4),
            SocketAddr::V6(v6) => Self::IPv6(v6),
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IPv4(addr) => write!(f, "{}", addr),
            Self::Domain(domain, port) => write!(f, "{}:{}", domain, port),
            Self::IPv6(addr) => write!(f, "{}", addr),
        }
    }
}

/// RFC 1928 Section 4 request frame.
#[derive(Debug, Clone)]
pub struct Request {
    pub command: Command,
    pub address: Address,
}

/// Read client greeting (VER | NMETHODS | METHODS).
pub async fn read_methods<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut header = [0u8; 2];
    reader.read_exact(&mut header).await?;
    if header[0] != SOCKS_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid SOCKS version: 0x{:02x}", header[0]),
        ));
    }

    let nmethods = header[1] as usize;
    let mut methods = vec![0u8; nmethods];
    reader.read_exact(&mut methods).await?;
    Ok(methods)
}

/// Write method selection response (VER | METHOD).
pub async fn write_auth_method<W: AsyncWrite + Unpin>(
    writer: &mut W,
    method: AuthMethod,
) -> io::Result<()> {
    writer.write_all(&[SOCKS_VERSION, method as u8]).await?;
    writer.flush().await
}

/// RFC 1929 Username/Password subnegotiation.
pub async fn authenticate_userpass<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    expected_user: &str,
    expected_pass: &str,
) -> io::Result<()> {
    let ver = stream.read_u8().await?;
    if ver != USERPASS_SUBNEG_VERSION {
        stream.write_all(&[USERPASS_SUBNEG_VERSION, 0x01]).await?;
        let _ = stream.flush().await;
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid RFC 1929 subnegotiation version: 0x{:02x}", ver),
        ));
    }

    let ulen = stream.read_u8().await? as usize;
    let mut username = vec![0u8; ulen];
    stream.read_exact(&mut username).await?;

    let plen = stream.read_u8().await? as usize;
    let mut password = vec![0u8; plen];
    stream.read_exact(&mut password).await?;

    if username != expected_user.as_bytes() || password != expected_pass.as_bytes() {
        stream.write_all(&[USERPASS_SUBNEG_VERSION, 0x01]).await?;
        let _ = stream.flush().await;
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Invalid SOCKS5 username or password",
        ));
    }

    stream.write_all(&[USERPASS_SUBNEG_VERSION, 0x00]).await?;
    stream.flush().await
}

/// Read RFC 1928 Section 4 request (VER | CMD | RSV | ATYP | DST.ADDR | DST.PORT).
pub async fn read_request<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Request> {
    let mut header = [0u8; 3];
    reader.read_exact(&mut header).await?;
    if header[0] != SOCKS_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid SOCKS5 request version: 0x{:02x}", header[0]),
        ));
    }
    let command = Command::from(header[1]);
    let address = Address::read_from(reader).await?;
    Ok(Request { command, address })
}

/// Write RFC 1928 Section 6 reply (VER | REP | RSV | ATYP | BND.ADDR | BND.PORT).
pub async fn write_reply<W: AsyncWrite + Unpin>(
    writer: &mut W,
    reply: Reply,
    bind_addr: &Address,
) -> io::Result<()> {
    let mut buf = BytesMut::with_capacity(32);
    buf.put_u8(SOCKS_VERSION);
    buf.put_u8(reply as u8);
    buf.put_u8(0x00); // RSV
    bind_addr.write_to_buf(&mut buf);
    writer.write_all(&buf).await?;
    writer.flush().await
}

/// RFC 1928 Section 7 UDP request/reply datagram.
/// Format: RSV(2) | FRAG(1) | ATYP(1) | ADDR | PORT(2) | DATA
pub struct UdpPacket {
    pub address: Address,
    pub data: Bytes,
}

impl UdpPacket {
    pub fn parse(raw: &[u8]) -> io::Result<Self> {
        if raw.len() < 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SOCKS5 UDP packet too short",
            ));
        }
        // RFC 1928 Section 7: RSV must be 0x0000; drop fragmented datagrams (FRAG != 0)
        if raw[0] != 0x00 || raw[1] != 0x00 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid SOCKS5 UDP RSV bytes",
            ));
        }
        if raw[2] != 0x00 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Fragmented SOCKS5 UDP packets are not supported",
            ));
        }

        let (address, addr_len) = Address::parse_from_slice(&raw[3..])?;
        let data = Bytes::copy_from_slice(&raw[3 + addr_len..]);
        Ok(Self { address, data })
    }

    pub fn encode(address: &Address, payload: &[u8]) -> BytesMut {
        let mut buf = BytesMut::with_capacity(3 + 32 + payload.len());
        buf.put_u16(0x0000); // RSV
        buf.put_u8(0x00); // FRAG = 0 (standalone)
        address.write_to_buf(&mut buf);
        buf.put_slice(payload);
        buf
    }
}
