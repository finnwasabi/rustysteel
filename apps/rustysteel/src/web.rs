//! Downloads over HTTPS with what Windows has built in, so its proxy settings and certificates count.
use std::{
    ffi::c_void,
    fs::File,
    io::{self, Write},
    path::Path,
};
use windows::{
    core::{w, Result, HSTRING, PCWSTR},
    Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts, URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
        WINHTTP_INTERNET_SCHEME_HTTPS, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_FLAG_NUMBER64, WINHTTP_QUERY_STATUS_CODE,
    },
};

const AGENT: &str = concat!("RustySteel/", env!("CARGO_PKG_VERSION"));

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> Result<Self> {
        if h.is_null() {
            Err(windows::core::Error::from_thread())
        } else {
            Ok(Self(h))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and not used again.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// An answer that is about to be read. The fields are closed in this order.
struct Answer {
    request: Handle,
    _server: Handle,
    _session: Handle,
    length: u64,
}

/// Plain HTTP is only for tests on this PC.
fn is_allowed(secure: bool, host: &str) -> bool {
    secure || host == "127.0.0.1"
}

fn open(url: &str) -> io::Result<Answer> {
    dial(url).map_err(plain)
}

/// Windows has no words of its own for what goes wrong on the way to a server.
fn plain(e: io::Error) -> io::Error {
    match e.raw_os_error().map(|c| c & 0xffff) {
        // Too slow, no such name, nobody there, cut off, not an answer
        Some(12002 | 12007 | 12029 | 12030 | 12152) => io::Error::other("The server was not reached. Check your internet connection"),
        _ => e,
    }
}

fn dial(url: &str) -> io::Result<Answer> {
    let wide: Vec<u16> = url.encode_utf16().collect();
    let mut parts = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        dwHostNameLength: u32::MAX,
        dwUrlPathLength: u32::MAX,
        ..Default::default()
    };
    // SAFETY: the address outlives the parts, which point into it, and every string and number lives through its call.
    unsafe {
        WinHttpCrackUrl(&wide, 0, &mut parts)?;
        let host = String::from_utf16_lossy(std::slice::from_raw_parts(parts.lpszHostName.0, parts.dwHostNameLength as usize));
        let path = String::from_utf16_lossy(std::slice::from_raw_parts(parts.lpszUrlPath.0, parts.dwUrlPathLength as usize));
        let secure = parts.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS;
        if !is_allowed(secure, &host) {
            return Err(io::Error::other("only secure addresses are used"));
        }
        let session = Handle::new(WinHttpOpen(
            &HSTRING::from(AGENT),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 30_000)?;
        let server = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), parts.nPort, 0))?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        // A redirect from HTTPS to HTTP is refused by Windows itself.
        let request = Handle::new(WinHttpOpenRequest(
            server.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let mut status = 0u32;
        let mut size = 4;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )?;
        if status != 200 {
            return Err(io::Error::other(format!("the server answered {status}")));
        }
        let mut length = 0u64;
        size = 8;
        // Not every answer has one.
        let _ = WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
            PCWSTR::null(),
            Some((&raw mut length).cast()),
            &mut size,
            std::ptr::null_mut(),
        );
        Ok(Answer {
            request,
            _server: server,
            _session: session,
            length,
        })
    }
}

impl Answer {
    /// Hands everything on piece by piece, until `take` fails.
    fn each(&self, mut take: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
        let mut buffer = vec![0u8; 1 << 16];
        let mut got = 0;
        loop {
            let mut n = 0;
            // SAFETY: the buffer is passed with its size.
            unsafe { WinHttpReadData(self.request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut n)? };
            if n == 0 {
                break;
            }
            got += n as u64;
            take(&buffer[..n as usize])?;
        }
        if self.length > 0 && got != self.length {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the connection ended too early"));
        }
        Ok(())
    }
}

/// A small file, refused when it is larger than `most`
pub fn get(url: &str, most: usize) -> io::Result<Vec<u8>> {
    let mut all = vec![];
    open(url)?.each(|part| {
        if all.len() + part.len() > most {
            return Err(io::Error::other("the answer is too large"));
        }
        all.extend_from_slice(part);
        Ok(())
    })?;
    Ok(all)
}

/// Writes a large file. `progress` gets how much is there and how much there will be, or 0. It ends the download with false.
/// A file that is not complete is removed.
pub fn save(url: &str, to: &Path, most: u64, mut progress: impl FnMut(u64, u64) -> bool) -> io::Result<()> {
    let answer = open(url)?;
    let mut file = File::create(to)?;
    let mut done = 0;
    let r = answer.each(|part| {
        done += part.len() as u64;
        if done > most {
            return Err(io::Error::other("the file is too large"));
        }
        if !progress(done, answer.length) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        file.write_all(part)
    });
    drop(file);
    if r.is_err() {
        let _ = std::fs::remove_file(to);
    }
    r.map_err(plain)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };

    /// Answers `path` with `data` on this PC, `times` times, and says where.
    pub fn serve(files: Vec<(&'static str, Vec<u8>)>, times: usize) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for _ in 0..times {
                let (mut s, _) = l.accept().unwrap();
                let mut lines = BufReader::new(s.try_clone().unwrap()).lines().map_while(std::result::Result::ok);
                let asked = lines.next().unwrap_or_default();
                let agent = lines.take_while(|l| !l.is_empty()).any(|l| l.starts_with("User-Agent: RustySteel/"));
                let path = asked.split(' ').nth(1).unwrap_or_default();
                let found = files.iter().find(|f| f.0 == path).filter(|_| agent);
                let missing = if path == "/refused" { "403 Forbidden" } else { "404 Not Found" };
                let (code, data) = found.map_or((missing, &[][..]), |f| ("200 OK", &f.1[..]));
                let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len());
                let _ = s.write_all(data);
            }
        });
        address
    }

    #[test]
    fn no_connection_is_said_in_words() {
        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let e = get(&format!("http://{nobody}/"), 1000).unwrap_err().to_string();
        assert!(e.contains("internet connection"), "{e}");
    }

    #[test]
    fn files_come_whole_or_not_at_all() {
        let big: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        let at = serve(vec![("/big?x=1", big.clone())], 5);
        assert_eq!(get(&format!("{at}/big?x=1"), 1 << 20).unwrap(), big);
        assert!(get(&format!("{at}/big?x=1"), 1000).is_err());
        assert!(get(&format!("{at}/none"), 1000).unwrap_err().to_string().contains("404"));

        let to = std::env::temp_dir().join(format!("rustysteel-web-{}", std::process::id()));
        let mut last = (0, 0);
        save(&format!("{at}/big?x=1"), &to, 1 << 20, |a, b| {
            last = (a, b);
            true
        })
        .unwrap();
        assert_eq!((last, std::fs::read(&to).unwrap().len()), ((300_000, 300_000), 300_000));
        assert!(save(&format!("{at}/big?x=1"), &to, 1 << 20, |_, _| false).is_err());
        assert!(!to.exists());
    }

    #[test]
    fn nothing_goes_over_an_open_line() {
        assert!(!is_allowed(false, "example.com") && is_allowed(true, "example.com"));
        assert!(get("http://example.com/", 10).unwrap_err().to_string().contains("secure"));
        assert!(get("nonsense", 10).is_err());
    }
}
