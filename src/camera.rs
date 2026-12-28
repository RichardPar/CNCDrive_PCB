//! Webcam pictures: from a UVC camera (nearly every USB webcam) through V4L2 on
//! Linux, and from any camera through Media Foundation on Windows.
//!
//! The camera is only running while somebody is asking for pictures.

use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Stop capturing this long after the last picture was asked for.
const IDLE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, serde::Serialize)]
pub struct Info {
    #[serde(skip)]
    pub path: String,
    pub name: String,
}

#[derive(Default)]
struct State {
    running: bool,
    wanted: Option<Instant>,
    /// Sequence number and JPEG data of the newest picture.
    frame: (u64, Arc<Vec<u8>>),
    error: Option<String>,
}

#[derive(Default, Clone)]
pub struct Camera(Arc<(Mutex<State>, Condvar)>);

impl Camera {
    /// The first webcam attached, if any.
    pub fn detect() -> Option<Info> {
        backend::detect()
    }

    /// A picture newer than the one numbered `after`. Blocks briefly.
    pub fn frame(&self, after: u64) -> Result<(u64, Arc<Vec<u8>>), String> {
        let (lock, news) = &*self.0;
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        s.wanted = Some(Instant::now());
        if !s.running {
            let info = backend::detect().ok_or("no webcam detected")?;
            s.running = true;
            s.error = None;
            let shared = self.clone();
            thread::Builder::new()
                .name("camera".into())
                .spawn(move || shared.capture(&info.path))
                .map_err(|e| e.to_string())?;
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        // A lower number than `after` means the server restarted: accept it.
        while s.frame.0 == after || s.frame.1.is_empty() {
            if let Some(e) = &s.error {
                return Err(e.clone());
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Err("the webcam is not sending pictures".into());
            };
            s = news.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        Ok((s.frame.0, s.frame.1.clone()))
    }

    fn capture(&self, path: &str) {
        let (lock, news) = &*self.0;
        let result = backend::stream(path, |jpeg| {
            let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
            s.frame = (s.frame.0 + 1, Arc::new(jpeg));
            news.notify_all();
            s.wanted.is_some_and(|t| t.elapsed() < IDLE)
        });
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        s.running = false;
        // Never show a picture from an earlier session as if it were live.
        s.frame.1 = Arc::default();
        s.error = result.err().map(|e| format!("webcam: {e}"));
        news.notify_all();
    }
}

/// A JPEG from a YUYV frame, for cameras that do not send JPEG themselves.
#[cfg(any(target_os = "linux", windows))]
fn encode_yuyv(data: &[u8], width: usize, height: usize, stride: usize) -> Option<Vec<u8>> {
    let stride = stride.max(width * 2);
    if width == 0 || height == 0 || width > 4096 || height > 4096 || data.len() < stride * (height - 1) + width * 2 {
        return None;
    }
    let mut ycbcr = Vec::with_capacity(width * height * 3);
    for row in data.chunks(stride).take(height) {
        for pair in row[..width * 2].as_chunks::<4>().0 {
            ycbcr.extend([pair[0], pair[1], pair[3], pair[2], pair[1], pair[3]]);
        }
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 75)
        .encode(&ycbcr, width as u16, height as u16, jpeg_encoder::ColorType::Ycbcr)
        .ok()?;
    Some(out)
}

#[cfg(windows)]
mod backend {
    use super::{Info, encode_yuyv};
    use std::io;
    use std::time::{Duration, Instant};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows::core::{GUID, PWSTR, Result};

    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

    fn failed(why: &str) -> windows::core::Error {
        windows::core::Error::new(windows::core::HRESULT(0x8000_4005_u32 as i32), why)
    }

    /// COM and Media Foundation, started for this thread. Declare it before
    /// anything that uses them, so that it is dropped after.
    struct Session;

    impl Session {
        fn start() -> Result<Session> {
            // SAFETY: each successful start is matched in `drop`.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                    CoUninitialize();
                    return Err(e);
                }
            }
            Ok(Session)
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: matches `start`.
            unsafe {
                let _ = MFShutdown();
                CoUninitialize();
            }
        }
    }

    fn attributes(key: &GUID, set: impl FnOnce(&IMFAttributes, &GUID) -> Result<()>) -> Result<IMFAttributes> {
        let mut made = None;
        // SAFETY: a valid place for the new object.
        unsafe { MFCreateAttributes(&mut made, 1)? };
        let made = made.ok_or_else(|| failed("Windows made no settings object"))?;
        set(&made, key)?;
        Ok(made)
    }

    fn devices() -> Result<Vec<IMFActivate>> {
        let wanted = attributes(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, |a, key| {
            // SAFETY: both are GUIDs that live as long as the program.
            unsafe { a.SetGUID(key, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID) }
        })?;
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        // SAFETY: the call fills in an array of `count` objects which are then
        // ours: each is moved out once, and the array freed.
        unsafe {
            MFEnumDeviceSources(&wanted, &mut list, &mut count)?;
            let found = (0..count as usize).filter_map(|i| std::ptr::read(list.add(i))).collect();
            CoTaskMemFree(Some(list.cast_const().cast()));
            Ok(found)
        }
    }

    fn text(device: &IMFActivate, key: &GUID) -> Option<String> {
        let (mut value, mut len) = (PWSTR::null(), 0);
        // SAFETY: on success `value` is a terminated string that we must free.
        unsafe {
            device.GetAllocatedString(key, &mut value, &mut len).ok()?;
            let text = value.to_string().ok();
            CoTaskMemFree(Some(value.0.cast_const().cast()));
            text
        }
    }

    fn cameras() -> Result<Vec<Info>> {
        let _session = Session::start()?;
        Ok(devices()?
            .iter()
            .filter_map(|d| {
                Some(Info {
                    path: text(d, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)?,
                    name: text(d, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)?,
                })
            })
            .collect())
    }

    /// The first camera. What was found is said in the program's window, which
    /// is all there is to go on when no picture appears.
    fn find() -> Option<Info> {
        match cameras() {
            Ok(found) => {
                let first = found.into_iter().next();
                match &first {
                    Some(info) => eprintln!("webcam: {}", info.name),
                    None => eprintln!("webcam: none found"),
                }
                first
            }
            Err(e) => {
                eprintln!("webcam: {e}");
                None
            }
        }
    }

    pub fn detect() -> Option<Info> {
        // On a thread of its own, so that COM starts out unused.
        std::thread::spawn(find).join().ok().flatten()
    }

    /// Capture until `deliver` returns false.
    pub fn stream(path: &str, mut deliver: impl FnMut(Vec<u8>) -> bool) -> io::Result<()> {
        let _session = Session::start().map_err(io::Error::other)?;
        let device = devices()
            .map_err(io::Error::other)?
            .into_iter()
            .find(|d| text(d, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK).as_deref() == Some(path))
            .ok_or_else(|| io::Error::other("the camera has gone"))?;
        // SAFETY: `device` is a video capture device.
        let source: IMFMediaSource = unsafe { device.ActivateObject() }.map_err(io::Error::other)?;
        let result = capture(&source, &mut deliver);
        // SAFETY: nothing uses the source after this.
        let _ = unsafe { source.Shutdown() };
        result.map_err(io::Error::other)
    }

    fn capture(source: &IMFMediaSource, deliver: &mut impl FnMut(Vec<u8>) -> bool) -> Result<()> {
        // Lets the reader turn whatever the camera sends into YUY2.
        let processing = attributes(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, |a, key| {
            // SAFETY: a GUID that lives as long as the program.
            unsafe { a.SetUINT32(key, 1) }
        })?;
        // SAFETY: calls on live COM objects, with pointers to locals.
        unsafe {
            let reader = MFCreateSourceReaderFromMediaSource(source, &processing)?;
            // The size nearest 640 x 480, in JPEG for preference.
            let (native, jpeg, size) = (0..)
                .map_while(|i| reader.GetNativeMediaType(VIDEO, i).ok())
                .filter_map(|t| {
                    let jpeg = t.GetGUID(&MF_MT_SUBTYPE).ok()? == MFVideoFormat_MJPG;
                    let size = t.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
                    Some((t, jpeg, size))
                })
                .min_by_key(|&(_, jpeg, size)| {
                    let (w, h) = ((size >> 32) as u32, size as u32);
                    (!jpeg, w.abs_diff(640) + h.abs_diff(480))
                })
                .ok_or_else(|| failed("the camera offers no picture format"))?;
            reader.SetCurrentMediaType(VIDEO, None, &native)?;
            if !jpeg {
                let wanted = MFCreateMediaType()?;
                wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_YUY2)?;
                wanted.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
                reader.SetCurrentMediaType(VIDEO, None, &wanted)?;
            }
            let current = reader.GetCurrentMediaType(VIDEO)?;
            let size = current.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((size >> 32) as usize, (size & 0xffff_ffff) as usize);
            let stride = current.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(width * 2, |s| (s as i32).unsigned_abs() as usize);

            let mut last = Instant::now();
            loop {
                let (mut flags, mut sample) = (0, None);
                reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                let ended = (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32;
                if flags & ended != 0 || last.elapsed() > Duration::from_secs(3) {
                    return Err(failed("the camera stopped sending pictures"));
                }
                // A tick without a picture.
                let Some(sample) = sample else { continue };
                last = Instant::now();
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut at, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut at, None, Some(&mut len))?;
                // The bytes are ours to read until `Unlock`.
                let data = std::slice::from_raw_parts(at, len as usize);
                let picture = if jpeg {
                    data.starts_with(&[0xff, 0xd8]).then(|| data.to_vec())
                } else {
                    encode_yuyv(data, width, height, stride)
                };
                buffer.Unlock()?;
                if let Some(picture) = picture
                    && !deliver(picture)
                {
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod backend {
    pub fn detect() -> Option<super::Info> {
        None
    }
    pub fn stream(_: &str, _: impl FnMut(Vec<u8>) -> bool) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// The handful of V4L2 calls needed, for 64-bit Linux.
#[cfg(target_os = "linux")]
mod backend {
    use super::{Info, encode_yuyv};
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    const CAPTURE: u32 = 1;
    const MMAP: u32 = 1;
    const CAP_CAPTURE: u32 = 0x0000_0001;
    const CAP_STREAMING: u32 = 0x0400_0000;
    const CAP_DEVICE_CAPS: u32 = 0x8000_0000;
    const MJPG: u32 = u32::from_le_bytes(*b"MJPG");
    const YUYV: u32 = u32::from_le_bytes(*b"YUYV");

    #[repr(C)]
    struct Capability {
        driver: [u8; 16],
        card: [u8; 32],
        bus: [u8; 32],
        version: u32,
        capabilities: u32,
        device_caps: u32,
        reserved: [u32; 3],
    }

    #[repr(C)]
    struct FormatDesc {
        index: u32,
        kind: u32,
        flags: u32,
        description: [u8; 32],
        pixelformat: u32,
        reserved: [u32; 4],
    }

    #[repr(C, align(8))]
    struct Format {
        kind: u32,
        pad: u32,
        width: u32,
        height: u32,
        pixelformat: u32,
        field: u32,
        bytesperline: u32,
        sizeimage: u32,
        rest: [u8; 176],
    }

    #[repr(C)]
    struct RequestBuffers {
        count: u32,
        kind: u32,
        memory: u32,
        reserved: [u32; 2],
    }

    #[repr(C)]
    struct Buffer {
        index: u32,
        kind: u32,
        bytesused: u32,
        flags: u32,
        field: u32,
        timestamp: [i64; 2],
        timecode: [u32; 4],
        sequence: u32,
        memory: u32,
        offset: u64,
        length: u32,
        reserved2: u32,
        request: u32,
    }

    // The kernel checks these sizes as part of each request number.
    const _: () = assert!(size_of::<Capability>() == 104);
    const _: () = assert!(size_of::<FormatDesc>() == 64);
    const _: () = assert!(size_of::<Format>() == 208);
    const _: () = assert!(size_of::<RequestBuffers>() == 20);
    const _: () = assert!(size_of::<Buffer>() == 88);

    const READ: u32 = 2;
    const WRITE: u32 = 1;
    const fn request<T>(dir: u32, nr: u32) -> u32 {
        (dir << 30) | ((size_of::<T>() as u32) << 16) | ((b'V' as u32) << 8) | nr
    }

    fn ioctl<T>(file: &File, request: u32, arg: &mut T) -> io::Result<()> {
        loop {
            // SAFETY: each request number carries the size of `T`, checked
            // above against the kernel's structures, and `arg` is exclusive.
            let r = unsafe { libc::ioctl(file.as_raw_fd(), request as _, std::ptr::from_mut(arg)) };
            if r >= 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    fn zeroed<T>() -> T {
        // SAFETY: only used for the plain integer structures above.
        unsafe { std::mem::zeroed() }
    }

    fn open(path: &str) -> io::Result<File> {
        OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path)
    }

    fn formats(file: &File) -> Vec<u32> {
        (0..32)
            .map_while(|index| {
                let mut d: FormatDesc = zeroed();
                (d.index, d.kind) = (index, CAPTURE);
                ioctl(file, request::<FormatDesc>(READ | WRITE, 2), &mut d).ok()?;
                Some(d.pixelformat)
            })
            .collect()
    }

    pub fn detect() -> Option<Info> {
        (0..64).find_map(|n| {
            let path = format!("/dev/video{n}");
            let file = open(&path).ok()?;
            let mut c: Capability = zeroed();
            ioctl(&file, request::<Capability>(READ, 0), &mut c).ok()?;
            let caps = if c.capabilities & CAP_DEVICE_CAPS != 0 { c.device_caps } else { c.capabilities };
            // Only UVC: a Pi has many other video devices that are not cameras.
            let usable = c.driver.starts_with(b"uvcvideo\0")
                && caps & CAP_CAPTURE != 0
                && caps & CAP_STREAMING != 0
                // Infrared sensors on laptops offer neither of these.
                && formats(&file).iter().any(|&f| f == MJPG || f == YUYV);
            let end = c.card.iter().position(|&b| b == 0).unwrap_or(c.card.len());
            usable.then(|| Info { path, name: String::from_utf8_lossy(&c.card[..end]).into_owned() })
        })
    }

    struct Mapping {
        at: *mut libc::c_void,
        len: usize,
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: `at` and `len` came from a successful mmap.
            unsafe { libc::munmap(self.at, self.len) };
        }
    }

    /// Capture until `deliver` returns false.
    pub fn stream(path: &str, mut deliver: impl FnMut(Vec<u8>) -> bool) -> io::Result<()> {
        let file = open(path)?;
        let mjpeg = formats(&file).contains(&MJPG);

        let mut f: Format = zeroed();
        f.kind = CAPTURE;
        (f.width, f.height) = (640, 480);
        f.pixelformat = if mjpeg { MJPG } else { YUYV };
        ioctl(&file, request::<Format>(READ | WRITE, 5), &mut f)?;
        if f.pixelformat != MJPG && f.pixelformat != YUYV {
            return Err(io::Error::other("unsupported picture format"));
        }
        let (width, height, stride) = (f.width as usize, f.height as usize, f.bytesperline as usize);

        let mut req: RequestBuffers = zeroed();
        (req.count, req.kind, req.memory) = (4, CAPTURE, MMAP);
        ioctl(&file, request::<RequestBuffers>(READ | WRITE, 8), &mut req)?;

        let mut buffers = Vec::new();
        for index in 0..req.count {
            let mut b: Buffer = zeroed();
            (b.index, b.kind, b.memory) = (index, CAPTURE, MMAP);
            ioctl(&file, request::<Buffer>(READ | WRITE, 9), &mut b)?;
            // SAFETY: the driver gave this offset and length for mapping.
            let at = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    b.length as usize,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    file.as_raw_fd(),
                    b.offset as libc::off_t,
                )
            };
            if at == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            buffers.push(Mapping { at, len: b.length as usize });
            ioctl(&file, request::<Buffer>(READ | WRITE, 15), &mut b)?;
        }
        let mut kind = CAPTURE as i32;
        ioctl(&file, request::<i32>(WRITE, 18), &mut kind)?;

        loop {
            let mut ready = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd.
            match unsafe { libc::poll(&mut ready, 1, 3000) } {
                0 => return Err(io::ErrorKind::TimedOut.into()),
                n if n < 0 => return Err(io::Error::last_os_error()),
                _ => {}
            }
            let mut b: Buffer = zeroed();
            (b.kind, b.memory) = (CAPTURE, MMAP);
            ioctl(&file, request::<Buffer>(READ | WRITE, 17), &mut b)?;
            let map = buffers.get(b.index as usize).ok_or_else(|| io::Error::other("bad buffer"))?;
            // SAFETY: the buffer is ours until it is queued again.
            let data = unsafe { std::slice::from_raw_parts(map.at.cast::<u8>(), (b.bytesused as usize).min(map.len)) };
            let jpeg = if f.pixelformat == MJPG {
                data.starts_with(&[0xff, 0xd8]).then(|| data.to_vec())
            } else {
                encode_yuyv(data, width, height, stride)
            };
            ioctl(&file, request::<Buffer>(READ | WRITE, 15), &mut b)?;
            if let Some(j) = jpeg
                && !deliver(j) {
                    break;
                }
        }
        // Closing the file also stops the stream.
        ioctl(&file, request::<i32>(WRITE, 19), &mut kind)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn encodes_uncompressed_frames() {
        let yuyv = vec![128u8; 64 * 32 * 2];
        let jpeg = super::encode_yuyv(&yuyv, 64, 32, 128).unwrap();
        assert!(jpeg.starts_with(&[0xff, 0xd8]) && jpeg.ends_with(&[0xff, 0xd9]));
        assert!(super::encode_yuyv(&yuyv[..100], 64, 32, 128).is_none());
    }
}
