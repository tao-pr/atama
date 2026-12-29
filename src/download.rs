//! The `download` action: saves the response body of a `GET` request to a
//! file (see [`download`]).
//!
//! The options of [`DownloadOptions`] make it safe for an address that
//! comes from a model or from the web:
//!
//! - `public_only=true` allows only `https` on port 443, and only public IP
//!   addresses. [`GuardedResolver`] examines the addresses that the
//!   connection uses, for the first request and for each redirect. So a name
//!   that changes its address after a check does not get past it.
//! - `allow_mime=` saves only the types of its list, and the file gets the
//!   extension of its type (see [`EXTENSIONS`]).
//! - `max_mb=` and `timeout=` limit the size and the time.
//! - `sandbox=workdir` saves only in the working directory (see
//!   [`Sandbox::check_write`]).
//!
//! A download never replaces a file, unless `overwrite=true` is set. A
//! second `report.pdf` becomes `report-2.pdf`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ureq::Agent;
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

use crate::actor::{Auth, with_auth};
use crate::agent_loop_openai_compat::agent_options::{format_duration, parse_duration};
use crate::protect::working_dir;
use crate::sandbox::Sandbox;

/// The types that `allow_mime=` can have, with the extensions of their
/// files. A new file gets the first extension.
pub const EXTENSIONS: [(&str, &[&str]); 20] = [
    ("application/pdf", &["pdf"]),
    (
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        &["docx"],
    ),
    (
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        &["xlsx"],
    ),
    (
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        &["pptx"],
    ),
    ("application/msword", &["doc"]),
    ("application/vnd.ms-excel", &["xls"]),
    ("application/json", &["json"]),
    ("application/xml", &["xml"]),
    ("application/zip", &["zip"]),
    ("application/gzip", &["gz", "tgz"]),
    ("text/csv", &["csv"]),
    ("text/html", &["html", "htm"]),
    ("text/markdown", &["md", "markdown"]),
    ("text/plain", &["txt", "text", "log"]),
    ("text/xml", &["xml"]),
    ("image/gif", &["gif"]),
    ("image/jpeg", &["jpg", "jpeg"]),
    ("image/png", &["png"]),
    ("image/svg+xml", &["svg"]),
    ("image/webp", &["webp"]),
];

/// The bytes of one MB of `max_mb=`.
const MB: u64 = 1_000_000;

/// The most bytes of a file name before its extension. A file system takes
/// at most 255 bytes for the whole name.
const MAX_STEM_BYTES: usize = 200;

/// The most characters of an error response that the error has.
const MAX_ERROR_CHARS: usize = 500;

/// The highest number after a file name, as in `report-9999.pdf`.
const MAX_SUFFIX: u32 = 9999;

/// The options of a `download` action, besides its address, `auth=`, `mime=`
/// and `output_dir=`. The default sets no limit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadOptions {
    /// `overwrite=true`: replace a file with the same name.
    pub overwrite: bool,
    /// `public_only=true`: only `https` to a public address.
    pub public_only: bool,
    /// `allow_mime=`: the types that the action saves. An empty list allows
    /// each type.
    pub allow_mime: Vec<String>,
    /// `max_mb=`: the largest file, in units of 1,000,000 bytes.
    pub max_mb: Option<u64>,
    /// `timeout=`: the most time of the whole download.
    pub timeout: Option<Duration>,
    /// `sandbox=workdir`: save only in the working directory.
    pub sandbox: bool,
}

impl DownloadOptions {
    /// The keys of the options in a job file.
    pub const KEYS: [&str; 6] = [
        "overwrite",
        "public_only",
        "allow_mime",
        "max_mb",
        "timeout",
        "sandbox",
    ];

    /// Reads the options. `take` returns the value of a key, if it is set.
    pub fn from_values(mut take: impl FnMut(&str) -> Option<String>) -> Result<Self, String> {
        let mut flag = |key: &str| match take(key).as_deref() {
            None | Some("false") => Ok(false),
            Some("true") => Ok(true),
            Some(value) => Err(format!("`{key}={value}` is not `true` or `false`")),
        };
        let (overwrite, public_only) = (flag("overwrite")?, flag("public_only")?);
        let mut allow_mime = Vec::new();
        for mime in take("allow_mime").iter().flat_map(|list| list.split(',')) {
            let mime = mime.trim().to_ascii_lowercase();
            if extensions(&mime).is_none() {
                let known: Vec<String> = EXTENSIONS
                    .iter()
                    .map(|(mime, _)| format!("`{mime}`"))
                    .collect();
                return Err(format!(
                    "`allow_mime=` does not know the type `{mime}`, expected {}",
                    known.join(", ")
                ));
            }
            allow_mime.push(mime);
        }
        let max_mb = take("max_mb")
            .map(|value| {
                value
                    .parse()
                    .ok()
                    .filter(|mb| (1..=u64::MAX / MB - 1).contains(mb))
                    .ok_or_else(|| format!("`max_mb={value}` is not a positive number"))
            })
            .transpose()?;
        let timeout = take("timeout")
            .map(|value| {
                parse_duration(&value).map_err(|_| {
                    format!(
                        "`timeout={value}` is not a duration, expected a positive number and a \
                         unit as in `90s`, `20m` or `1h`"
                    )
                })
            })
            .transpose()?;
        Ok(DownloadOptions {
            overwrite,
            public_only,
            allow_mime,
            max_mb,
            timeout,
            sandbox: Sandbox::parse_option(take("sandbox").as_deref())?,
        })
    }

    /// The options that are set, as the `key=value` params of the action.
    pub fn params(&self) -> Vec<String> {
        let mut params = Vec::new();
        if self.overwrite {
            params.push("overwrite=true".to_string());
        }
        if self.public_only {
            params.push("public_only=true".to_string());
        }
        if !self.allow_mime.is_empty() {
            params.push(format!("allow_mime={}", self.allow_mime.join(",")));
        }
        if let Some(max) = self.max_mb {
            params.push(format!("max_mb={max}"));
        }
        if let Some(timeout) = self.timeout {
            params.push(format!("timeout={}", format_duration(timeout)));
        }
        if self.sandbox {
            params.push("sandbox=workdir".to_string());
        }
        params
    }
}

/// The extensions of the files of the type `mime`, or `None` for a type
/// that [`EXTENSIONS`] does not have.
fn extensions(mime: &str) -> Option<&'static [&'static str]> {
    EXTENSIONS
        .iter()
        .find(|(known, _)| *known == mime)
        .map(|(_, extensions)| *extensions)
}

/// The address of the action: `url`, or else the only line of `input`.
pub fn address<'a>(url: Option<&'a str>, input: &'a str) -> Result<&'a str, String> {
    if let Some(url) = url {
        return Ok(url);
    }
    let url = input.trim();
    match url.lines().count() {
        0 => Err("`download` needs a URL in its params or an input".to_string()),
        1 => Ok(url),
        lines => Err(format!(
            "`download` saves one URL, but its input has {lines} lines. To save one file for \
             each line, use `foreach download`"
        )),
    }
}

/// Sends a `GET` request to `url`, saves the response body in `output_dir`,
/// or in `atama/` in the temporary directory of the system, and returns the
/// path of the file. The file has the last part of the path of `url` as its
/// name (see [`file_name`]).
///
/// Fails if the request fails, the status is not 2xx, a rule of `options`
/// refuses the file, or the file cannot be written. A failed download
/// leaves no file, and does not change a file that exists.
pub fn download(
    url: &str,
    auth: Option<&Auth>,
    mime: Option<&str>,
    output_dir: Option<&str>,
    options: &DownloadOptions,
) -> Result<String, String> {
    let dir = output_dir.map_or_else(|| std::env::temp_dir().join("atama"), PathBuf::from);
    let sandbox = match options.sandbox {
        true => Some(Sandbox::new(&working_dir()?)?),
        false => None,
    };
    if let Some(sandbox) = &sandbox {
        sandbox.check_write(&dir.to_string_lossy())?;
    }
    let mut config = Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(options.timeout);
    let agent = if options.public_only {
        // A proxy hides the address of the server, so the action does not
        // use the proxy variables of the environment.
        config = config.https_only(true).proxy(None);
        Agent::with_parts(
            config.build(),
            DefaultConnector::default(),
            GuardedResolver::new(public_only),
        )
    } else {
        Agent::new_with_config(config.build())
    };
    save(&agent, url, auth, mime, &dir, options)
}

/// [`download`] with the HTTP client `agent`, into the directory `dir`.
pub fn save(
    agent: &Agent,
    url: &str,
    auth: Option<&Auth>,
    mime: Option<&str>,
    dir: &Path,
    options: &DownloadOptions,
) -> Result<String, String> {
    let late = || {
        let limit = format_duration(options.timeout.unwrap_or_default());
        format!("the download of `{url}` did not finish in {limit}")
    };
    let mut request = with_auth(agent, agent.get(url), auth)?;
    if let Some(mime) = mime {
        request = request.header("Accept", mime);
    } else if !options.allow_mime.is_empty() {
        request = request.header("Accept", options.allow_mime.join(", "));
    }
    let mut response = request.call().map_err(|err| match err {
        ureq::Error::Timeout(_) => late(),
        err => format!("request to `{url}` failed: {err}"),
    })?;
    let status = response.status();
    if !status.is_success() {
        let body = response.body_mut().read_to_string().unwrap_or_default();
        let body: String = body.trim().chars().take(MAX_ERROR_CHARS).collect();
        return Err(format!("`{url}` responded with {status}: {body}"));
    }

    let mut extension = None;
    if !options.allow_mime.is_empty() {
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or_default().trim())
            .map(str::to_ascii_lowercase)
            .filter(|mime| !mime.is_empty())
            .ok_or_else(|| {
                format!("`{url}` has no `Content-Type`, so `allow_mime=` does not allow it")
            })?;
        if !options.allow_mime.contains(&mime) {
            return Err(format!(
                "`{url}` has the type `{mime}`, which `allow_mime=` does not allow"
            ));
        }
        extension = extensions(&mime);
    }
    let max_bytes = options.max_mb.map(|mb| mb * MB);
    let too_large = || {
        let max = options.max_mb.unwrap_or_default();
        format!("`{url}` is larger than {max} MB (`max_mb={max}`)")
    };
    if let (Some(max), Some(length)) = (max_bytes, response.body().content_length())
        && length > max
    {
        return Err(too_large());
    }

    fs::create_dir_all(dir)
        .map_err(|err| format!("cannot create directory `{}`: {err}", dir.display()))?;
    let name = file_name(url, extension);
    // With `overwrite=true`, the file that exists stays until the download is
    // complete.
    let new_name = match options.overwrite {
        true => format!(".{name}.part"),
        false => name.clone(),
    };
    let (mut file, path) = create_new(dir, &new_name)?;
    // Stream to the file, so a large download does not have to fit in memory.
    let reader = response.body_mut().as_reader();
    let limit = max_bytes.map_or(u64::MAX, |max| max + 1);
    let saved = io::copy(&mut reader.take(limit), &mut file)
        .map_err(|err| {
            if is_timeout(&err) {
                return late();
            }
            format!("cannot save `{url}` to `{}`: {err}", path.display())
        })
        .and_then(|bytes| match max_bytes {
            Some(max) if bytes > max => Err(too_large()),
            _ => Ok(path.clone()),
        })
        .and_then(|path| {
            if !options.overwrite {
                return Ok(path);
            }
            let target = dir.join(&name);
            fs::rename(&path, &target)
                .map(|()| target.clone())
                .map_err(|err| format!("cannot replace `{}`: {err}", target.display()))
        });
    if saved.is_err() {
        let _ = fs::remove_file(&path);
    }
    Ok(saved?.display().to_string())
}

/// Whether `err`, an error of the response body, is the end of the time.
fn is_timeout(err: &io::Error) -> bool {
    err.get_ref()
        .and_then(|err| err.downcast_ref::<ureq::Error>())
        .is_some_and(|err| matches!(err, ureq::Error::Timeout(_)))
}

/// Makes a new file with the name `name` in `dir`. If a file, a directory or
/// a link has the name, the new file gets a number before its extension, as
/// in `report-2.pdf`. Two processes cannot get the same file.
fn create_new(dir: &Path, name: &str) -> Result<(File, PathBuf), String> {
    let (stem, extension) = split_extension(name);
    for number in 1..=MAX_SUFFIX {
        let path = match number {
            1 => dir.join(name),
            _ => dir.join(format!("{stem}-{number}{extension}")),
        };
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(format!("cannot create file `{}`: {err}", path.display())),
        }
    }
    Err(format!(
        "cannot create file `{}`, because {MAX_SUFFIX} files have this name",
        dir.join(name).display()
    ))
}

/// `name` in two parts: before the extension, and the extension with its
/// dot. `report.pdf` gives `report` and `.pdf`. The dot at the start of a
/// hidden file is not an extension.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// The name of the file of `url`: the last part of its path, or `download`
/// if this is empty or not a safe file name. A long name is cut.
///
/// `extensions` are the extensions of the type of the file, if it is known.
/// If the name has none of them, it gets the first one: `2401.12345` becomes
/// `2401.12345.pdf`.
pub fn file_name(url: &str, extensions: Option<&[&str]>) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let path = path.split_once("://").map_or(path, |(_, rest)| rest);
    let name = path.split_once('/').map_or("", |(_, path)| path);
    let name = match name.rsplit('/').next().unwrap_or_default() {
        "" | "." | ".." => "download",
        name => name,
    };
    let (mut stem, mut extension) = split_extension(name);
    let known = |extensions: &[&str]| {
        extensions
            .iter()
            .any(|known| extension[1.min(extension.len())..].eq_ignore_ascii_case(known))
    };
    let new_extension;
    // A long text after the last dot is not an extension.
    if extension.len() > 20 || extensions.is_some_and(|extensions| !known(extensions)) {
        (stem, extension) = (name, "");
        if let Some(extensions) = extensions {
            new_extension = format!(".{}", extensions[0]);
            extension = &new_extension;
        }
    }
    let end = (0..=stem.len().min(MAX_STEM_BYTES))
        .rev()
        .find(|end| stem.is_char_boundary(*end))
        .unwrap_or(0);
    format!("{}{extension}", &stem[..end])
}

/// A rule for a connection: the URI of the request, and an IP address of
/// its server. An error refuses the connection.
pub type AddressRule = fn(&Uri, IpAddr) -> Result<(), String>;

/// A resolver that gives an address to the connection only if its rule
/// allows all addresses of the server. `ureq` resolves the server of each
/// redirect too, and connects only to the addresses of its resolver.
#[derive(Debug)]
pub struct GuardedResolver {
    rule: AddressRule,
    inner: DefaultResolver,
}

impl GuardedResolver {
    pub fn new(rule: AddressRule) -> Self {
        GuardedResolver {
            rule,
            inner: DefaultResolver::default(),
        }
    }
}

impl Resolver for GuardedResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addresses = self.inner.resolve(uri, config, timeout)?;
        for address in addresses.iter() {
            (self.rule)(uri, address.ip()).map_err(|message| {
                ureq::Error::Io(io::Error::new(ErrorKind::PermissionDenied, message))
            })?;
        }
        Ok(addresses)
    }
}

/// The rule of `public_only=true`: `https` on port 443, and a public
/// address.
pub fn public_only(uri: &Uri, address: IpAddr) -> Result<(), String> {
    if uri.scheme_str() != Some("https") || uri.port_u16().is_some_and(|port| port != 443) {
        return Err(format!(
            "`{uri}` is not `https` on port 443 (`public_only=true`)"
        ));
    }
    if !is_public(address) {
        return Err(format!(
            "`{}` has the address {address}, which is not public (`public_only=true`)",
            uri.host().unwrap_or_default()
        ));
    }
    Ok(())
}

/// Whether `address` is an address of the public internet. The special
/// blocks are from the registries of IANA.
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => is_public_v6(address),
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_documentation()
        || a == 0
        // Shared addresses of providers, also of VPNs such as Tailscale.
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        // Tests of network devices.
        || (a == 198 && (18..20).contains(&b))
        // Multicast, reserved and broadcast.
        || a >= 224)
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let [a, b, ..] = address.segments();
    // All public addresses are in 2000::/3. This leaves out ::1, local
    // addresses, and an IPv4 address in an IPv6 address.
    (0x2000..0x4000).contains(&a)
        // Special protocols, such as Teredo.
        && !(a == 0x2001 && b < 0x200)
        // Documentation.
        && !(a == 0x2001 && b == 0xdb8)
        && !(a == 0x3fff && b < 0x1000)
        // 6to4 has an IPv4 address in it.
        && a != 0x2002
}
