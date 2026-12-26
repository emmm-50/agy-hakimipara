//! eSpeak NG has process-wide state and a global callback. Run it only in a
//! one-shot child in synchronous retrieval mode, never using the audio device.
use nix::libc::{self, c_char, c_int, c_uint, c_void};
use std::{
    ffi::CString,
    io::{self, Read, Write},
    ptr,
    sync::Mutex,
};

static SAMPLES: Mutex<Vec<i16>> = Mutex::new(Vec::new());

unsafe extern "C" fn collect(wav: *const i16, count: c_int, _events: *mut c_void) -> c_int {
    if wav.is_null() || count <= 0 {
        return 0;
    }
    let Ok(mut samples) = SAMPLES.lock() else {
        return 1;
    };
    if samples.len() + count as usize > 10 * 1024 * 1024 {
        return 1;
    }
    // eSpeak owns this slice for the duration of this callback.
    samples.extend_from_slice(unsafe { std::slice::from_raw_parts(wav, count as usize) });
    0
}

pub(crate) fn system_worker() -> io::Result<()> {
    let mut input = String::new();
    io::stdin().take(4097).read_to_string(&mut input)?;
    if input.is_empty() || input.len() > 4096 {
        return Err(io::Error::other("invalid voice input"));
    }
    let text = CString::new(input)?;
    type Callback = unsafe extern "C" fn(*const i16, c_int, *mut c_void) -> c_int;
    // Load the installed ABI at runtime so the host and other engines work on
    // machines without eSpeak NG. The worker exits immediately after one call.
    let rate = unsafe {
        let lib = libc::dlopen(
            c"libespeak-ng.so.1".as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        if lib.is_null() {
            return Err(io::Error::other("missing libespeak-ng.so.1"));
        }
        macro_rules! symbol {
            ($name:literal,$sig:ty) => {{
                let addr = libc::dlsym(lib, $name.as_ptr());
                if addr.is_null() {
                    return Err(io::Error::other("unsupported eSpeak NG ABI"));
                }
                std::mem::transmute::<*mut c_void, $sig>(addr)
            }};
        }
        let init = symbol!(
            c"espeak_Initialize",
            unsafe extern "C" fn(c_int, c_int, *const c_char, c_int) -> c_int
        );
        let voice = symbol!(
            c"espeak_SetVoiceByName",
            unsafe extern "C" fn(*const c_char) -> c_int
        );
        let callback = symbol!(c"espeak_SetSynthCallback", unsafe extern "C" fn(Callback));
        let synth = symbol!(
            c"espeak_Synth",
            unsafe extern "C" fn(
                *const c_void,
                usize,
                c_uint,
                c_int,
                c_uint,
                c_uint,
                *mut c_uint,
                *mut c_void,
            ) -> c_int
        );
        // AUDIO_OUTPUT_SYNCHRONOUS, no phoneme output, don't exit on missing data.
        let rate = init(2, 0, ptr::null(), 0x8000);
        if rate <= 0 || voice(c"cmn".as_ptr()) != 0 {
            return Err(io::Error::other("missing Mandarin voice"));
        }
        callback(collect);
        // POS_CHARACTER, UTF-8, no SSML or phoneme interpretation.
        if synth(
            text.as_ptr().cast(),
            text.as_bytes_with_nul().len(),
            0,
            1,
            0,
            1,
            ptr::null_mut(),
            ptr::null_mut(),
        ) != 0
        {
            return Err(io::Error::other("synthesis failed"));
        }
        rate as u32
    };
    let samples = SAMPLES.lock().map_err(|_| io::Error::other("voice lock"))?;
    if samples.is_empty() {
        return Err(io::Error::other("empty audio"));
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    let bytes = 2 * samples.len() as u32;
    wav_header(&mut out, rate, bytes)?;
    for x in samples.iter() {
        out.write_all(&x.to_le_bytes())?
    }
    out.flush()
}

pub(super) fn wav_header(mut out: impl Write, rate: u32, bytes: u32) -> io::Result<()> {
    out.write_all(b"RIFF")?;
    out.write_all(&(bytes + 36).to_le_bytes())?;
    out.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0")?;
    out.write_all(&rate.to_le_bytes())?;
    out.write_all(&(2 * rate).to_le_bytes())?;
    out.write_all(b"\x02\0\x10\0data")?;
    out.write_all(&bytes.to_le_bytes())?;
    Ok(())
}
