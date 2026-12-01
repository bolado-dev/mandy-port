//! Small, verified patches to the title's code before it runs.
//!
//! `VICTORY_RENDER_SCALE=<name>`: the Series S render scale is a fixed 2/3
//! (1280x720 internal for 1920x1080 out), loaded by a
//! `vmovss xmm0, [rip+disp32]` at `f+0x28ef6b2` (the FSR upscaler's render
//! size, vtable `f+0x6300b50` slot 10). Each name points that displacement
//! at another constant the image's `.rdata` already holds; the constants
//! themselves are not touched (other code reads them).
//!
//! Only with DLSS taking the upscaling (`VICTORY_DLSS=1`, Streamline
//! loaded). The title's own upscaler DLL is a shipping FSR4 build with the
//! fixed 720p->1080p Quality model only
//! (`amd_fidelityfx_upscaler_xbox_fsr4_full_720p1080p_..._opt2.dll`): any
//! other render size fails its context ("maxRenderSize must be 1280x720 ...
//! The per-frame renderSize must be 1280x720"), the jitter-phase query that
//! follows then leaves the phase count at 0, and the title divides by it at
//! its first upscaling (`div [this+0x10c]` at `f+0x28f03e8`). With DLSS the
//! context is made at the shipping size and DLSS upscales from the size
//! asked (`victory_hle::modules::fidelityfx`).

/// One RIP-relative displacement to swap, at a known instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DispPatch {
    pub name: &'static str,
    /// RVA of the instruction.
    pub rva: usize,
    /// The instruction's bytes before its displacement (opcode, ModRM).
    pub prefix: &'static [u8],
    /// Total instruction length; the displacement is the 4 bytes after
    /// `prefix`, and RIP-relative targets count from `rva + len`.
    pub len: usize,
    pub old_disp: u32,
    pub new_disp: u32,
    /// The 4 bytes the new target must hold.
    pub new_target_bytes: [u8; 4],
}

/// The render-scale load: `vmovss xmm0, [rip+0x0386E2A2]` (2/3 at
/// `f+0x615d95c`), retargeted to `target` holding `value`.
const fn render_scale(name: &'static str, target: usize, value: f32) -> DispPatch {
    DispPatch {
        name,
        rva: 0x28ef6b2,
        prefix: &[0xC5, 0xFA, 0x10, 0x05],
        len: 8,
        old_disp: 0x0386_E2A2,
        new_disp: (target - (0x28ef6b2 + 8)) as u32,
        new_target_bytes: value.to_le_bytes(),
    }
}

/// 0.5 at `f+0x5fc6edc`: 960x540 (2x, the "performance" ratio).
pub const RENDER_SCALE_HALF: DispPatch = render_scale("render scale 2/3 -> 1/2", 0x5fc6edc, 0.5);
/// 1/1.7 at `f+0x616e058`: 1129x635 (the "balanced" ratio).
pub const RENDER_SCALE_BALANCED: DispPatch = render_scale("render scale 2/3 -> 1/1.7", 0x616e058, f32::from_bits(0x3F16_9697));
/// 0.6 at `f+0x615a220`: 1152x648 (1.67x).
pub const RENDER_SCALE_0_6: DispPatch = render_scale("render scale 2/3 -> 0.6", 0x615a220, 0.6);

/// The render-scale names `VICTORY_RENDER_SCALE` knows.
pub const RENDER_SCALES: [(&str, DispPatch); 3] =
    [("half", RENDER_SCALE_HALF), ("balanced", RENDER_SCALE_BALANCED), ("0.6", RENDER_SCALE_0_6)];

/// Why a `VICTORY_RENDER_SCALE` value patches nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Unknown(String),
    /// Not with the title's own (fixed 720p->1080p) FSR4 upscaling.
    NeedsDlss,
}

/// The patch a `VICTORY_RENDER_SCALE` value asks for: `Ok(None)` when unset,
/// `0` or `2/3`. Pure, for tests.
pub fn render_scale_for(value: Option<&str>, dlss: bool) -> Result<Option<DispPatch>, Refused> {
    let value = match value.map(str::trim) {
        None | Some("") | Some("0") | Some("2/3") => return Ok(None),
        Some(v) => v,
    };
    let patch = RENDER_SCALES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(value))
        .map(|&(_, p)| p)
        .ok_or_else(|| Refused::Unknown(value.to_owned()))?;
    if !dlss {
        return Err(Refused::NeedsDlss);
    }
    Ok(Some(patch))
}

/// What [`DispPatch::check`] found wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    OutOfImage,
    Opcode(Vec<u8>),
    /// The displacement is neither the old nor the new one.
    Disp(u32),
    AlreadyApplied,
    Target([u8; 4]),
}

impl DispPatch {
    /// Offset of the displacement inside `image` (the image as mapped,
    /// RVA 0 at index 0).
    pub fn disp_offset(&self) -> usize {
        self.rva + self.prefix.len()
    }

    /// Checks `image` holds the expected instruction and that the new
    /// target holds the expected value. Pure, for tests.
    pub fn check(&self, image: &[u8]) -> Result<(), Mismatch> {
        debug_assert_eq!(self.prefix.len() + 4, self.len);
        let insn = image
            .get(self.rva..self.rva + self.len)
            .ok_or(Mismatch::OutOfImage)?;
        if &insn[..self.prefix.len()] != self.prefix {
            return Err(Mismatch::Opcode(insn[..self.prefix.len()].to_vec()));
        }
        let disp = u32::from_le_bytes(insn[self.prefix.len()..].try_into().unwrap());
        if disp == self.new_disp {
            return Err(Mismatch::AlreadyApplied);
        }
        if disp != self.old_disp {
            return Err(Mismatch::Disp(disp));
        }
        let target = (self.rva + self.len)
            .checked_add_signed(self.new_disp as i32 as isize)
            .ok_or(Mismatch::OutOfImage)?;
        let at: [u8; 4] = image
            .get(target..target + 4)
            .ok_or(Mismatch::OutOfImage)?
            .try_into()
            .unwrap();
        if at != self.new_target_bytes {
            return Err(Mismatch::Target(at));
        }
        Ok(())
    }
}

/// The patches `VICTORY_RENDER_SCALE` asks for (none when unset, unknown,
/// or without DLSS: warned).
pub fn wanted_from_env(dlss: bool) -> Vec<DispPatch> {
    let value = std::env::var("VICTORY_RENDER_SCALE").ok();
    match render_scale_for(value.as_deref(), dlss) {
        Ok(p) => p.into_iter().collect(),
        Err(Refused::Unknown(v)) => {
            tracing::warn!(value = v, "VICTORY_RENDER_SCALE: known values are half, balanced, 0.6; ignored");
            Vec::new()
        }
        Err(Refused::NeedsDlss) => {
            tracing::warn!(
                value = value.as_deref().unwrap_or(""),
                "VICTORY_RENDER_SCALE: needs DLSS taking the upscaling (VICTORY_DLSS=1, Streamline loaded); \
                 the title's FSR4 takes 1280x720 only and the title would divide by zero at f+0x28f03e8; ignored"
            );
            Vec::new()
        }
    }
}

/// Applies the patches `VICTORY_RENDER_SCALE` asks for to the mapped
/// image at `base` (`size` bytes); `dlss`: DLSS takes the title's
/// upscaling. Must run before any title code. A patch whose bytes do not
/// match is skipped with a warning.
///
/// # Safety
/// `base..base+size` must be the mapped title image, with no title code
/// running.
#[cfg(windows)]
pub unsafe fn apply_from_env(base: usize, size: usize, dlss: bool) -> usize {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut applied = 0;
    for patch in wanted_from_env(dlss) {
        // SAFETY: the caller's contract; a mapped image is readable whole.
        let image = unsafe { std::slice::from_raw_parts(base as *const u8, size) };
        if let Err(why) = patch.check(image) {
            tracing::warn!(
                patch = patch.name,
                rva = format_args!("{:#x}", patch.rva),
                ?why,
                "code patch skipped: bytes do not match"
            );
            continue;
        }
        let at = base + patch.disp_offset();
        let mut old = 0;
        // SAFETY: `at..at+4` is inside the mapped image (checked above).
        if unsafe { VirtualProtect(at as _, 4, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
            tracing::warn!(patch = patch.name, error = %std::io::Error::last_os_error(), "code patch skipped: VirtualProtect failed");
            continue;
        }
        // SAFETY: writable now, and no title code runs yet; restoring the
        // protection we changed and flushing our own process's code.
        unsafe {
            (at as *mut u32).write_unaligned(patch.new_disp.to_le());
            VirtualProtect(at as _, 4, old, &mut old);
            FlushInstructionCache(GetCurrentProcess(), at as _, 4);
        }
        tracing::info!(
            patch = patch.name,
            at = format_args!("f+{:#x}", patch.rva),
            old_disp = format_args!("{:#010x}", patch.old_disp),
            new_disp = format_args!("{:#010x}", patch.new_disp),
            "code patched"
        );
        applied += 1;
    }
    applied
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: DispPatch = RENDER_SCALE_HALF;

    fn image_for(p: &DispPatch) -> Vec<u8> {
        let target = p.rva + p.len + p.new_disp as usize;
        let mut img = vec![0u8; target + 16];
        img[p.rva..p.rva + 4].copy_from_slice(p.prefix);
        img[p.rva + 4..p.rva + 8].copy_from_slice(&p.old_disp.to_le_bytes());
        img[target..target + 4].copy_from_slice(&p.new_target_bytes);
        img
    }

    fn image() -> Vec<u8> {
        image_for(&P)
    }

    #[test]
    fn half_targets_match_the_notes() {
        assert_eq!(P.disp_offset(), 0x28ef6b6);
        assert_eq!(P.new_disp, 0x036D_7822);
        assert_eq!(P.rva + P.len + P.new_disp as usize, 0x5fc6edc);
        assert_eq!(P.rva + P.len + P.old_disp as usize, 0x615d95c);
        assert_eq!(P.new_target_bytes, [0x00, 0x00, 0x00, 0x3F]);
    }

    /// The constants as found in the image's `.rdata`, and the sizes the
    /// title's `vcvttss2si(scale * 1920 / 1080)` makes of them.
    #[test]
    fn scales_point_at_the_image_constants() {
        let size = |p: &DispPatch| {
            let s = f32::from_le_bytes(p.new_target_bytes);
            ((s * 1920.0) as i32, (s * 1080.0) as i32)
        };
        assert_eq!(RENDER_SCALE_BALANCED.new_target_bytes, [0x97, 0x96, 0x16, 0x3F]);
        assert_eq!(RENDER_SCALE_BALANCED.new_disp, 0x0387_E99E);
        assert_eq!(RENDER_SCALE_0_6.new_target_bytes, [0x9A, 0x99, 0x19, 0x3F]);
        assert_eq!(RENDER_SCALE_0_6.new_disp, 0x0386_AB66);
        assert_eq!(size(&RENDER_SCALE_HALF), (960, 540));
        assert_eq!(size(&RENDER_SCALE_BALANCED), (1129, 635));
        assert_eq!(size(&RENDER_SCALE_0_6), (1152, 648));
        for (_, p) in RENDER_SCALES {
            assert_eq!(p.check(&image_for(&p)), Ok(()), "{}", p.name);
            // Every target is in .rdata (read-only), inside the image.
            let target = p.rva + p.len + p.new_disp as usize;
            assert!((0x5f41000..0x5f41000 + 0x8a0c0c).contains(&target), "{}", p.name);
        }
    }

    #[test]
    fn values_need_dlss_and_a_known_name() {
        assert_eq!(render_scale_for(None, true), Ok(None));
        assert_eq!(render_scale_for(Some("0"), false), Ok(None));
        assert_eq!(render_scale_for(Some("2/3"), true), Ok(None));
        assert_eq!(render_scale_for(Some("HALF"), true), Ok(Some(RENDER_SCALE_HALF)));
        assert_eq!(render_scale_for(Some("balanced"), true), Ok(Some(RENDER_SCALE_BALANCED)));
        assert_eq!(render_scale_for(Some("0.6"), true), Ok(Some(RENDER_SCALE_0_6)));
        assert_eq!(render_scale_for(Some("half"), false), Err(Refused::NeedsDlss));
        assert_eq!(render_scale_for(Some("quarter"), true), Err(Refused::Unknown("quarter".into())));
    }

    #[test]
    fn accepts_the_expected_bytes() {
        assert_eq!(P.check(&image()), Ok(()));
    }

    #[test]
    fn refuses_anything_else() {
        let mut img = image();
        img[P.rva + 2] = 0x11;
        assert!(matches!(P.check(&img), Err(Mismatch::Opcode(_))));

        let mut img = image();
        img[P.rva + 4] ^= 1;
        assert!(matches!(P.check(&img), Err(Mismatch::Disp(_))));

        let mut img = image();
        img[P.rva + 4..P.rva + 8].copy_from_slice(&P.new_disp.to_le_bytes());
        assert_eq!(P.check(&img), Err(Mismatch::AlreadyApplied));

        let mut img = image();
        let target = P.rva + P.len + P.new_disp as usize;
        img[target + 3] = 0x40;
        assert!(matches!(P.check(&img), Err(Mismatch::Target(_))));

        // Another scale's constant where this one's should be.
        let mut img = image_for(&RENDER_SCALE_0_6);
        let target = RENDER_SCALE_0_6.rva + 8 + RENDER_SCALE_0_6.new_disp as usize;
        img[target..target + 4].copy_from_slice(&0.5f32.to_le_bytes());
        assert!(matches!(RENDER_SCALE_0_6.check(&img), Err(Mismatch::Target(_))));

        assert_eq!(P.check(&image()[..P.rva + 4]), Err(Mismatch::OutOfImage));
        let mut short = image();
        short.truncate(P.rva + P.len + P.new_disp as usize + 2);
        assert_eq!(P.check(&short), Err(Mismatch::OutOfImage));
    }
}
