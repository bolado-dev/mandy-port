//! Experiment (`VICTORY_VA_LOG=<file>`): every buffer of 1 MiB or more the
//! layer makes, with its GPU address, its bytes, the tick it was made
//! (`GetTickCount64`, the clock of NVIDIA Aftermath's dumps) and the code
//! that asked for it. A GPU crash dump names the destroyed buffers whose
//! addresses a faulting read fell in, with their ticks but not what they
//! were: this says what they were (the page faults of 28/11).

use std::io::Write;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

fn file() -> Option<&'static Mutex<std::io::BufWriter<std::fs::File>>> {
    static FILE: OnceLock<Option<Mutex<std::io::BufWriter<std::fs::File>>>> = OnceLock::new();
    FILE.get_or_init(|| {
        let path = std::env::var("VICTORY_VA_LOG").ok().filter(|p| !p.is_empty())?;
        let file = std::fs::File::create(&path).ok()?;
        tracing::info!("buffers of 1 MiB or more are written to {path} with their GPU address (VICTORY_VA_LOG)");
        Some(Mutex::new(std::io::BufWriter::with_capacity(64 << 10, file)))
    })
    .as_ref()
}

/// Notes a buffer just made (`kind` says by which maker; `at`, who asked).
pub(crate) fn note(kind: &str, buffer: &ID3D12Resource, size: u64, at: &std::panic::Location<'_>) {
    if size < (1 << 20) {
        return;
    }
    let Some(file) = file() else { return };
    // SAFETY: a live buffer; plain queries.
    let (va, tick) = unsafe {
        (
            buffer.GetGPUVirtualAddress(),
            windows_sys::Win32::System::SystemInformation::GetTickCount64(),
        )
    };
    let mut f = file.lock().unwrap_or_else(|e| e.into_inner());
    let _ = writeln!(f, "{tick} {kind} {va:#x} {:#x} {size} {}:{}", va + size, at.file(), at.line());
    // Flushed every line: a lost device ends the process soon after.
    let _ = f.flush();
}
