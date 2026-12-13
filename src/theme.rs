use windows::core::PCWSTR;
use windows::Win32::System::Registry::*;

use crate::native_interop::wide_str;
use crate::native_interop::Color;
use windows::Win32::Graphics::Gdi::*;

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Color,
    pub foreground: Color,
    pub muted: Color,
    pub border: Color,
    pub input: Color,
    pub button: Color,
    pub accent: Color,
}

pub fn palette(dark: bool) -> Palette {
    let colors = if dark {
        [
            "#2B2B2B", "#F2F2F2", "#9A9A9A", "#3C3C3C", "#1C1C1C", "#3C3C3C", "#8AB4F8",
        ]
    } else {
        [
            "#FFFFFF", "#1A1A1A", "#6B6B6B", "#D8D8D8", "#F3F3F3", "#F3F3F3", "#0067C0",
        ]
    };
    Palette {
        background: Color::from_hex(colors[0]),
        foreground: Color::from_hex(colors[1]),
        muted: Color::from_hex(colors[2]),
        border: Color::from_hex(colors[3]),
        input: Color::from_hex(colors[4]),
        button: Color::from_hex(colors[5]),
        accent: Color::from_hex(colors[6]),
    }
}

pub fn ui_font(dpi: u32, height: i32, weight: i32) -> HFONT {
    let name = wide_str(crate::i18n::font_name());
    unsafe {
        CreateFontW(
            (height as f64 * dpi as f64 / 96.0).round() as i32,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_TT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(name.as_ptr()),
        )
    }
}

const REGISTRY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const REGISTRY_KEY: &str = "SystemUsesLightTheme";

/// Check if the system is in dark mode by reading the registry
pub fn is_dark_mode() -> bool {
    !is_light_theme()
}

fn is_light_theme() -> bool {
    unsafe {
        let path = wide_str(REGISTRY_PATH);
        let key_name = wide_str(REGISTRY_KEY);

        let mut hkey = HKEY::default();
        let result = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR::from_raw(path.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        );

        if result.is_err() {
            return false; // Default to dark mode
        }

        let mut data: u32 = 0;
        let mut data_size: u32 = std::mem::size_of::<u32>() as u32;
        let result = RegQueryValueExW(
            hkey,
            PCWSTR::from_raw(key_name.as_ptr()),
            None,
            None,
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut data_size),
        );

        let _ = RegCloseKey(hkey);

        if result.is_err() {
            return false; // Default to dark mode
        }

        data == 1
    }
}
