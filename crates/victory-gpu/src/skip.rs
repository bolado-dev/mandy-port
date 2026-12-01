//! Title passes whose result is not seen, left out where they are recorded
//! (`VICTORY_SKIP_PASSES`, off by default): their draws and dispatches are
//! dropped before the layer binds, refreshes or copies anything for them,
//! so the recording, the submission's preparation, our copies and the
//! card's time all go down. Nothing else changes: barriers, clears,
//! fences and queries the title records around them still run, and a
//! target a left-out pass would have drawn keeps what it held (cleared by
//! the title, or the frame before).
//!
//! `VICTORY_SKIP_PASSES=<level>,<level>..` (combinable; `+` also
//! separates them, for launchers that split their variables at commas):
//! - `mirror`: the characters' mirror reflection, a whole G-buffer (six
//!   1280x736 targets and a depth image) for a viewport of a few percent of
//!   it (170x114 in the prologue's cell, 324 draws, 4.8 ms of card,
//!   `research_notes\re\R4-pases.md`). Its programs say so in their names
//!   (`*MirrorReflection*`, and the hair's `CS_ResolveToMirrorGBuffer`):
//!   their draws go, and the first one names the pass's depth image; from
//!   then on, geometry drawn into that depth image under a viewport of
//!   under a tenth of it goes too (the hair strands), while the full-screen
//!   passes that close it (depth resolve, stencil quads, the background
//!   fill: six vertices or fewer) still run.
//! - `rays`: the screen probes' stages between their rays and the resolve
//!   whose output the stand-in for the indirect light replaces
//!   ([`crate::ambient`]): `CS_ScreenProbes_Inject`,
//!   `RadianceSpatialFilter`, `ResponsivenessSpatialFilter`,
//!   `PrefilterRadianceMips`, `CS_FinalGather_*`; and everything of
//!   `raymiss`. Only while that stand-in is on (no rays run).
//! - `raymiss`: the ray-miss programs (`CS_ScreenProbe_RayMiss`,
//!   `sr_tracing CS_RayMiss*`) and the materials' ray-hit resolves
//!   (`CS_RaytracingResolve_*`, ~150 indirect dispatches a frame): there
//!   are no rays to miss or hit. Only while the stand-in is on.
//! - `denoise`: the reflections' denoiser up to (not including) its history
//!   update, after which the stand-in holds the reflections
//!   ([`crate::ambient::Role::Reflections`]); by hash ([`DENOISE`]), as
//!   its programs' names are shared with other families. Only while the
//!   stand-in is on. Changes the picture (the screen-space reflections are
//!   no longer filtered).
//! - `pointshadows`: depth-only draws into 256x256 16-bit depth images (the
//!   point and cube lights' shadow maps, 727 draws, 1.5 ms): those lights
//!   cast no shadows of what is drawn there.
//! - `shadowmask2`: the screen's shadow mask (`CS_GenerateShadowMasks_
//!   Checkerboard*`, 2.3 ms in one dispatch) two frames out of four (it
//!   already alternates halves of a checkerboard frame by frame: skipping
//!   every other frame would starve one half): each half is updated every
//!   fourth frame instead of every second.
//!
//! The programs are known by the entry name their container keeps (its
//! `PSV0` part ends it in `_Wrapped`), looked at once per container and
//! only with the switch set. A line per second gives what was left out
//! ([`log`]); the first draws of each program and the targets each level
//! recognised are logged once.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// Levels, and the classes of programs they leave out.
pub(crate) const MIRROR: u8 = 1;
pub(crate) const RAYS: u8 = 2;
pub(crate) const RAYMISS: u8 = 4;
pub(crate) const DENOISE: u8 = 8;
pub(crate) const POINT: u8 = 16;
pub(crate) const MASK2: u8 = 32;

/// The levels by name, as `VICTORY_SKIP_PASSES` and the log name them.
const LEVELS: [(&str, u8); 6] = [
    ("mirror", MIRROR),
    ("rays", RAYS),
    ("raymiss", RAYMISS),
    ("denoise", DENOISE),
    ("pointshadows", POINT),
    ("shadowmask2", MASK2),
];

/// Parts of entry names, by class.
const NAMES: &[(&str, u8)] = &[
    ("MirrorReflection", MIRROR),
    ("CS_ResolveToMirrorGBuffer", MIRROR),
    ("_RayMiss", RAYMISS),
    ("CS_RaytracingResolve_", RAYMISS),
    ("CS_ScreenProbes_Inject_", RAYS),
    ("CS_ScreenProbes_RadianceSpatialFilter_", RAYS),
    ("CS_ScreenProbes_ResponsivenessSpatialFilter_", RAYS),
    ("CS_ScreenProbes_PrefilterRadianceMips_", RAYS),
    ("CS_FinalGather_", RAYS),
    ("CS_GenerateShadowMasks_Checkerboard", MASK2),
];

/// The reflections' denoiser in the cell (`sr_denoising`): SpatialFilter_Std,
/// SpatialFilter, BilateralBlurTilingClear, TemporalResolve2_Opaque_
/// FrameStatistics, BilateralBlur. Not its history update (6fad2980..).
const DENOISE_HASHES: &[&str] = &[
    "63381c3250b287fa",
    "ff6fdf23ce0b9048",
    "ac0a990d1e4100f9",
    "71883e40620a567a",
    "dce085c07b9414b6",
];

/// What `VICTORY_SKIP_PASSES` names, as level bits (`rays` takes `raymiss`
/// along), and the names it did not know.
fn parse(spec: &str) -> (u8, Vec<String>) {
    let mut on = 0;
    let mut unknown = Vec::new();
    for word in spec.split([',', '+', ';']).map(|w| w.trim().to_ascii_lowercase()).filter(|w| !w.is_empty()) {
        match LEVELS.iter().find(|(n, _)| *n == word) {
            Some(&(_, RAYS)) => on |= RAYS | RAYMISS,
            Some(&(_, bit)) => on |= bit,
            None => unknown.push(word),
        }
    }
    (on, unknown)
}

/// The levels on (0: off).
pub(crate) fn levels() -> u8 {
    static ON: OnceLock<u8> = OnceLock::new();
    *ON.get_or_init(|| {
        let spec = std::env::var("VICTORY_SKIP_PASSES").unwrap_or_default();
        let (on, unknown) = parse(&spec);
        if on != 0 || !unknown.is_empty() {
            tracing::info!(
                levels = %names(on),
                unknown = ?unknown,
                "skip passes (VICTORY_SKIP_PASSES): title passes left out where they are recorded"
            );
        }
        on
    })
}

/// The levels in `bits`, by name.
fn names(bits: u8) -> String {
    let n: Vec<&str> = LEVELS.iter().filter(|(_, b)| bits & b != 0).map(|(n, _)| *n).collect();
    if n.is_empty() { "none".to_owned() } else { n.join(",") }
}

/// The entry name a container's `PSV0` part keeps (it ends in `_Wrapped`).
fn entry_name(psv0: &[u8]) -> Option<&str> {
    const END: &[u8] = b"_Wrapped";
    let end = psv0.windows(END.len()).position(|w| w == END)? + END.len();
    let start = psv0[..end]
        .iter()
        .rposition(|&c| !(c.is_ascii_alphanumeric() || c == b'_'))
        .map_or(0, |i| i + 1);
    std::str::from_utf8(&psv0[start..end]).ok()
}

/// The classes of the program with hash `hash` (16 hex digits) and entry
/// name `name`.
fn classes(hash: &str, name: Option<&str>) -> u8 {
    let by_name = name.map_or(0, |n| NAMES.iter().filter(|(part, _)| n.contains(part)).fold(0, |c, (_, bit)| c | bit));
    by_name | if DENOISE_HASHES.contains(&hash) { DENOISE } else { 0 }
}

/// For a new container: the classes of its program among the levels on,
/// and its entry name if it has one of them (for the log).
pub(crate) fn classify(hash: &str, container: &[u8]) -> (u8, Option<Box<str>>) {
    let on = levels();
    if on == 0 {
        return (0, None);
    }
    let parsed = victory_shader::Container::parse(container).ok();
    let name = parsed.as_ref().and_then(|c| c.part(victory_shader::FourCC::PSV0)).and_then(|p| entry_name(p.data));
    let c = classes(hash, name) & on;
    (c, (c != 0).then(|| name.unwrap_or("?").into()))
}

/// Draws and dispatches left out since the last [`log`], by level.
static LEFT: [[AtomicU64; 2]; 6] = [const { [const { AtomicU64::new(0) }; 2] }; 6];

fn index(level: u8) -> usize {
    level.trailing_zeros() as usize
}

/// A draw (`dispatch` false) or dispatch of `level` was left out.
pub(crate) fn left_out(level: u8, dispatch: bool) {
    LEFT[index(level)][usize::from(dispatch)].fetch_add(1, Ordering::Relaxed);
}

/// Programs logged the first time one of their draws was left out, by
/// level: up to [`LOGGED_MAX`] each.
static LOGGED: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
const LOGGED_MAX: u32 = 48;

/// Logs a program the first time a draw or dispatch of it is left out.
pub(crate) fn note_program(level: u8, stage: &str, hash: &str, name: &str) {
    let n = LOGGED[index(level)].fetch_add(1, Ordering::Relaxed);
    if n < LOGGED_MAX {
        tracing::info!(level = names(level), stage, hash, name, "skip passes: a program left out (first time)");
    } else if n == LOGGED_MAX {
        tracing::info!(level = names(level), "skip passes: more programs left out, not logged");
    }
}

/// The mirror pass's depth images (title resources), as its programs'
/// draws named them.
static MIRROR_DEPTHS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

/// Whether `depth` is one of the mirror pass's depth images.
pub(crate) fn mirror_depth(depth: usize) -> bool {
    depth != 0 && MIRROR_DEPTHS.iter().any(|d| d.load(Ordering::Relaxed) == depth)
}

/// A draw of the mirror's programs into `depth` (`what`: its size and
/// format, for the log): it is the pass's depth image from now on.
pub(crate) fn mirror_depth_seen(depth: usize, what: impl FnOnce() -> String) {
    if depth == 0 || mirror_depth(depth) {
        return;
    }
    for d in &MIRROR_DEPTHS {
        if d.compare_exchange(0, depth, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            tracing::info!(
                depth = format_args!("{depth:#x}"),
                image = what(),
                "skip passes: the mirror pass is known by this depth image (its small-viewport geometry is left out)"
            );
            return;
        }
    }
    static FULL: std::sync::Once = std::sync::Once::new();
    FULL.call_once(|| tracing::info!("skip passes: more than 4 mirror depth images; later ones not tracked"));
}

/// Whether a depth image of `width` x `height` in DXGI format `format`,
/// bound with no render target, is a point light's shadow map.
pub(crate) fn point_shadow(width: u64, height: u32, format: u32, targets: usize) -> bool {
    // R16_TYPELESS, D16_UNORM, R16_UNORM.
    targets == 0 && width == 256 && height == 256 && matches!(format, 53 | 55 | 56)
}

/// Logs a point shadow map the first time it is bound (up to 32).
pub(crate) fn note_point(depth: usize, what: impl FnOnce() -> String) {
    static SEEN: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < 32 && !seen.contains(&depth) {
        seen.push(depth);
        tracing::info!(
            depth = format_args!("{depth:#x}"),
            image = what(),
            "skip passes: a point shadow map (its depth-only draws are left out)"
        );
    }
}

/// `shadowmask2`: whether frame `frame`'s shadow mask is left out (two
/// frames out of four).
pub(crate) fn mask_frame_left(frame: u64) -> bool {
    frame / 2 % 2 == 1
}

/// With the frame-rate line: what was left out per frame.
pub(crate) fn log(frames: f64) {
    let on = levels();
    if on == 0 {
        return;
    }
    let mut parts = Vec::new();
    let mut total = [0.0; 2];
    for (name, bit) in LEVELS {
        if on & bit == 0 {
            continue;
        }
        let i = index(bit);
        let d = LEFT[i][0].swap(0, Ordering::Relaxed) as f64 / frames;
        let x = LEFT[i][1].swap(0, Ordering::Relaxed) as f64 / frames;
        total[0] += d;
        total[1] += x;
        parts.push(format!("{name} {d:.0} draws {x:.0} dispatches"));
    }
    tracing::info!(
        "skipped passes per frame: {:.0} draws, {:.0} dispatches ({})",
        total[0],
        total[1],
        parts.join("; ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_named_and_combine() {
        assert_eq!(parse(""), (0, vec![]));
        assert_eq!(parse("mirror"), (MIRROR, vec![]));
        assert_eq!(parse("rays"), (RAYS | RAYMISS, vec![]));
        assert_eq!(parse(" Mirror , rays,pointshadows,shadowmask2"), (MIRROR | RAYS | RAYMISS | POINT | MASK2, vec![]));
        assert_eq!(parse("mirror+rays"), (MIRROR | RAYS | RAYMISS, vec![]));
        assert_eq!(parse("raymiss,denoise,what"), (RAYMISS | DENOISE, vec!["what".to_owned()]));
        assert_eq!(names(MIRROR | MASK2), "mirror,shadowmask2");
    }

    #[test]
    fn the_entry_name_is_the_string_that_ends_wrapped() {
        let psv = b"\0\0SV_Position\0MSNC_VS_MirrorReflectionPedTransformSkinD_c3076064_Wrapped\0\x01";
        assert_eq!(entry_name(psv), Some("MSNC_VS_MirrorReflectionPedTransformSkinD_c3076064_Wrapped"));
        assert_eq!(entry_name(b"CS_X_Wrapped"), Some("CS_X_Wrapped"));
        assert_eq!(entry_name(b"\0SV_Position\0"), None);
    }

    #[test]
    fn programs_are_classed_by_name_and_hash() {
        let c = |n| classes("0000000000000000", Some(n));
        assert_eq!(c("MSNC_VS_MirrorReflectionPedTransformSkinD_c3076064_Wrapped"), MIRROR);
        assert_eq!(c("PS_MirrorReflectionDeferredTextured_5cbcacdf_Wrapped"), MIRROR);
        assert_eq!(c("CS_ResolveToMirrorGBuffer_6e781040_Wrapped"), MIRROR);
        assert_eq!(c("CS_ScreenProbe_RayMiss_80a88544_Wrapped"), RAYMISS);
        assert_eq!(c("CS_RayMiss_Volumetrics_3c5d8c00_Wrapped"), RAYMISS);
        assert_eq!(c("CS_RaytracingResolve_ae7b7f3c_Wrapped"), RAYMISS);
        assert_eq!(c("CS_FinalGather_0_1_1_0_a1d0fa7d_Wrapped"), RAYS);
        assert_eq!(c("CS_ScreenProbes_Inject_19876d57_Wrapped"), RAYS);
        assert_eq!(c("CS_GenerateShadowMasks_Checkerboard_NoHair_5e982407_Wrapped"), MASK2);
        // Kept: the resolve the stand-in replaces, the ray activation (left
        // out by the stand-in itself), the hair's own shadow mask, the
        // character draws of the main G-buffer.
        assert_eq!(c("CS_ScreenProbes_TemporalResolve_ReflectiveCaustics_a911b49c_Wrapped"), 0);
        assert_eq!(c("CS_ScreenProbes_ActivateRays_d60186e6_Wrapped"), 0);
        assert_eq!(c("CS_GenerateShadowMasks_HairOnly_13d14336_Wrapped"), 0);
        assert_eq!(c("MSNC_VS_PedTransformSkinD_c3076064_Wrapped"), 0);
        assert_eq!(classes("71883e40620a567a", None), DENOISE);
        assert_eq!(classes("6fad2980c2774c90", None), 0);
        for h in DENOISE_HASHES {
            assert!(h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        }
    }

    #[test]
    fn point_maps_and_mask_frames() {
        assert!(point_shadow(256, 256, 53, 0));
        assert!(!point_shadow(256, 256, 53, 1));
        assert!(!point_shadow(768, 768, 53, 0));
        assert!(!point_shadow(256, 256, 19, 0));
        let left: Vec<bool> = (0..8).map(mask_frame_left).collect();
        assert_eq!(left, [false, false, true, true, false, false, true, true]);
    }
}
