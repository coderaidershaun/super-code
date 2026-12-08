//! Provides the connection to the Postgres database a person names by URL, to support
//! a store on any server, local or hosted, so that a dead or wrong endpoint is said
//! plainly, never hangs a command and never shows its password.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use postgres::config::{Host, SslMode};
use postgres::{Client, Config};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tokio_postgres_rustls::MakeRustlsConnect;

/// How long a connection may take before the endpoint counts as unreachable,
/// when the URL does not say.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one statement may run: the store's statements take milliseconds.
const STATEMENT_TIMEOUT_MS: u32 = 15_000;
/// A connection that stops answering is noticed within about 20 seconds.
const KEEPALIVE_IDLE: Duration = Duration::from_secs(10);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
const KEEPALIVE_RETRIES: u32 = 2;

/// How the server's certificate is checked, as `sslmode` says: `prefer` and
/// `require` encrypt without checking, as libpq does; `verify-ca` checks the
/// chain and `verify-full` the host name too.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Verify {
    Nothing,
    Chain,
    Full,
}

/// A database endpoint: what to connect with, and how to name it to a person.
#[derive(Clone)]
pub struct Endpoint {
    config: Config,
    verify: Verify,
    root_cert: Option<PathBuf>,
    client_cert: Option<(PathBuf, PathBuf)>,
    shown: String,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.shown)
    }
}

impl Endpoint {
    /// Reads a connection URL, `postgres://user:password@host:port/database?...`,
    /// or libpq's `key=value` form.
    ///
    /// # Errors
    /// Why the text is not a connection string; never with the text itself,
    /// which may hold a password.
    pub fn parse(url: &str) -> Result<Endpoint, String> {
        let url = url.trim();
        let (rest, ours) = take_tls_options(url);
        let mut config: Config = rest
            .parse()
            .map_err(|error| format!("not a Postgres connection URL: {error}"))?;
        let verify = match ours.mode.as_deref() {
            Some("verify-full") => Verify::Full,
            Some("verify-ca") => Verify::Chain,
            _ => Verify::Nothing,
        };
        if verify != Verify::Nothing {
            config.ssl_mode(SslMode::Require);
        }
        if config.get_connect_timeout().is_none() {
            config.connect_timeout(CONNECT_TIMEOUT);
        }
        config
            .keepalives_idle(KEEPALIVE_IDLE)
            .keepalives_interval(KEEPALIVE_INTERVAL)
            .keepalives_retries(KEEPALIVE_RETRIES);
        if config.get_application_name().is_none() {
            config.application_name("super-code");
        }
        let client_cert = match (ours.cert, ours.key) {
            (Some(cert), Some(key)) => Some((cert, key)),
            (None, None) => None,
            _ => return Err("sslcert and sslkey go together; the URL gives one".to_owned()),
        };
        let shown = shown(&config);
        Ok(Endpoint {
            config,
            verify,
            root_cert: ours.root_cert,
            client_cert,
            shown,
        })
    }

    /// The endpoint as a person reads it, `postgres://user@host:port/database`,
    /// with no password.
    #[must_use]
    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// Opens a connection whose statements end after a bounded time.
    ///
    /// # Errors
    /// Why it could not connect, in words, as [`Unreachable`].
    pub fn connect(&self) -> Result<Client, Unreachable> {
        let tls = self.tls().map_err(|cause| Unreachable { cause })?;
        let mut client = self
            .config
            .connect(MakeRustlsConnect::new(tls))
            .map_err(|error| Unreachable {
                cause: cause_of(&error),
            })?;
        client
            .batch_execute(&format!("SET statement_timeout = {STATEMENT_TIMEOUT_MS}"))
            .map_err(|error| Unreachable {
                cause: cause_of(&error),
            })?;
        Ok(client)
    }

    fn tls(&self) -> Result<ClientConfig, String> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let builder = ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|error| format!("TLS: {error}"))?;
        let builder = if self.verify == Verify::Nothing {
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(Unchecked(provider)))
        } else {
            let roots = self.roots()?;
            let full = rustls::client::WebPkiServerVerifier::builder_with_provider(
                Arc::new(roots),
                provider,
            )
            .build()
            .map_err(|error| format!("TLS: {error}"))?;
            if self.verify == Verify::Full {
                builder.with_webpki_verifier(full)
            } else {
                builder
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(ChainOnly(full)))
            }
        };
        match &self.client_cert {
            None => Ok(builder.with_no_client_auth()),
            Some((cert, key)) => {
                let read = |path: &PathBuf| format!("cannot read {}", path.display());
                let certs = CertificateDer::pem_file_iter(cert)
                    .and_then(Iterator::collect::<Result<Vec<_>, _>>)
                    .map_err(|_| read(cert))?;
                let key = PrivateKeyDer::from_pem_file(key).map_err(|_| read(key))?;
                builder
                    .with_client_auth_cert(certs, key)
                    .map_err(|error| format!("TLS: {error}"))
            }
        }
    }

    /// The authorities a verified certificate must chain to: the `sslrootcert`
    /// file when the URL names one, else the public ones the binary carries.
    fn roots(&self) -> Result<RootCertStore, String> {
        let mut roots = RootCertStore::empty();
        match &self.root_cert {
            None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
            Some(path) => {
                let certs = CertificateDer::pem_file_iter(path)
                    .and_then(Iterator::collect::<Result<Vec<_>, _>>)
                    .map_err(|_| format!("cannot read sslrootcert {}", path.display()))?;
                roots.add_parsable_certificates(certs);
            }
        }
        Ok(roots)
    }
}

/// Why an endpoint could not be reached, in words a person can act on.
#[derive(Debug, Clone)]
pub struct Unreachable {
    pub cause: String,
}

/// The TLS settings of libpq that the client crate does not read, taken out of
/// a URL's query; the rest of the URL is left as it was.
#[derive(Default)]
struct TlsOptions {
    mode: Option<String>,
    root_cert: Option<PathBuf>,
    cert: Option<PathBuf>,
    key: Option<PathBuf>,
}

fn take_tls_options(url: &str) -> (String, TlsOptions) {
    let mut ours = TlsOptions::default();
    let Some((base, query)) = url.split_once('?') else {
        return (url.to_owned(), ours);
    };
    let mut kept = Vec::new();
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let path = || Some(PathBuf::from(percent_decoded(value)));
        match key {
            "sslmode" if value.starts_with("verify-") => ours.mode = Some(value.to_owned()),
            "sslrootcert" => ours.root_cert = path(),
            "sslcert" => ours.cert = path(),
            "sslkey" => ours.key = path(),
            _ => kept.push(pair),
        }
    }
    if kept.is_empty() {
        return (base.to_owned(), ours);
    }
    (format!("{base}?{}", kept.join("&")), ours)
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes
            .get(at + 1..at + 3)
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[at], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 3;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `postgres://user@host:port/database`, built from the parsed settings so
/// that no password can be in it.
fn shown(config: &Config) -> String {
    let mut text = "postgres://".to_owned();
    if let Some(user) = config.get_user() {
        let _ = write!(text, "{user}@");
    }
    let ports = config.get_ports();
    let hosts: Vec<String> = config
        .get_hosts()
        .iter()
        .enumerate()
        .map(|(at, host)| {
            let port = ports.get(at).or(ports.first()).copied().unwrap_or(5432);
            match host {
                Host::Tcp(name) => format!("{name}:{port}"),
                Host::Unix(path) => format!("[{}]:{port}", path.display()),
            }
        })
        .collect();
    if hosts.is_empty() {
        text.push_str("localhost");
    }
    text.push_str(&hosts.join(","));
    let _ = write!(text, "/{}", config.get_dbname().unwrap_or("-"));
    text
}

/// The cause of a failed connection or statement, in plain words: what is
/// wrong first, the client's own text after it.
pub fn cause_of(error: &postgres::Error) -> String {
    if let Some(db) = error.as_db_error() {
        let what = match db.code().code() {
            "28P01" | "28000" => "authentication failed",
            "3D000" => "no such database",
            "3F000" => "no such schema",
            "42501" => "no permission",
            "53300" => "the server has too many connections",
            "57P01" | "57P02" | "57P03" => "the server is shutting down or starting",
            "57014" => "a statement took too long",
            _ => "the server refused",
        };
        return format!("{what}: {}", db.message());
    }
    let mut chain = Vec::new();
    let mut source: Option<&dyn std::error::Error> = Some(error);
    while let Some(error) = source {
        chain.push(error.to_string());
        source = error.source();
    }
    let text = chain.join(": ").to_lowercase();
    let what = if text.contains("refused") {
        "connection refused"
    } else if text.contains("lookup") || text.contains("nodename") || text.contains("resolve") {
        "cannot resolve the host"
    } else if text.contains("timed out") || text.contains("timeout") {
        "no answer in time"
    } else if text.contains("certificate") || text.contains("tls") || text.contains("ssl") {
        "TLS failed"
    } else if text.contains("no such file") {
        "no server at that socket"
    } else if error.is_closed() || text.contains("closed") || text.contains("reset") {
        "the connection was lost"
    } else {
        "cannot connect"
    };
    format!("{what}: {}", chain.join(": "))
}

/// Whether an error means the connection is gone, so a new one may succeed.
pub fn is_lost(error: &postgres::Error, client: &Client) -> bool {
    if client.is_closed() || error.is_closed() {
        return true;
    }
    match error.code() {
        Some(code) => {
            let code = code.code();
            code.starts_with("08") || code.starts_with("57P")
        }
        None => error.as_db_error().is_none(),
    }
}

/// Encrypts without checking the certificate: libpq's `prefer` and `require`.
#[derive(Debug)]
struct Unchecked(Arc<CryptoProvider>);

impl ServerCertVerifier for Unchecked {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, signed, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, signed, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Checks the chain and not the host name: libpq's `verify-ca`.
#[derive(Debug)]
struct ChainOnly(Arc<rustls::client::WebPkiServerVerifier>);

impl ServerCertVerifier for ChainOnly {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self
            .0
            .verify_server_cert(end, intermediates, name, ocsp, now)
        {
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidForName))
            | Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::NotValidForNameContext { .. },
            )) => Ok(ServerCertVerified::assertion()),
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls12_signature(message, cert, signed)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls13_signature(message, cert, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}
