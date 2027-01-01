//! The phone's graphics chip draws the shell, through a Mesa of our own (os/oneplus12/graphics).
//!
//! The session names the folder of that Mesa in `TABULA_GRAPHICS`, if the chip's driver runs. Only the
//! shell draws with it. Everything that the shell starts gets the processor's renderer as before: the
//! pages of Beacon are drawn in a sandbox that does not know the chip.

use std::{env, path::Path};

const FOLDER: &str = "TABULA_GRAPHICS";
/// What makes Mesa draw with the processor, set by the session for all programs.
const PROCESSOR: [(&str, &str); 2] = [("LIBGL_ALWAYS_SOFTWARE", "1"), ("GALLIUM_DRIVER", "llvmpipe")];

/// What makes this process draw with the chip: our Mesa, which reaches it through Vulkan, and pictures
/// for the X server in memory that both share.
fn chip(folder: &str) -> [(&'static str, String); 5] {
    [
        ("__EGL_VENDOR_LIBRARY_FILENAMES", format!("{folder}/share/glvnd/egl_vendor.d/50_mesa.json")),
        ("VK_DRIVER_FILES", format!("{folder}/share/vulkan/icd.d/freedreno_icd.json")),
        ("MESA_LOADER_DRIVER_OVERRIDE", "zink".into()),
        ("LIBGL_KOPPER_DRI2", "1".into()),
        ("MESA_VK_WSI_DEBUG", "sw".into()),
    ]
}

/// Call this first in `main`, while the process has one thread.
pub fn choose() {
    let Ok(folder) = env::var(FOLDER) else { return };
    let chip = chip(&folder);
    if !chip.iter().take(2).all(|(_, file)| Path::new(file).is_file()) {
        env::remove_var(FOLDER);
        return;
    }
    PROCESSOR.iter().for_each(|(name, _)| env::remove_var(name));
    chip.iter().for_each(|(name, value)| env::set_var(name, value));
}

/// Call this when the window is there. The renderer has read what it needs by then.
pub fn chosen() {
    let Ok(folder) = env::var(FOLDER) else { return };
    chip(&folder).iter().for_each(|(name, _)| env::remove_var(name));
    PROCESSOR.iter().for_each(|(name, value)| env::set_var(name, value));
    env::remove_var(FOLDER);
}
