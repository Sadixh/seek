//! Catalogue of Windows settings pages reachable through documented
//! `ms-settings:` URIs and Control Panel canonical names.
//!
//! Targets are fixed strings compiled into Seek; no part of a query is ever
//! passed to a launched command.

/// A Windows setting entry.
#[derive(Clone, Copy, Debug)]
pub struct WinSetting {
    /// Stable id, also the localisation key suffix (`setting.<id>`).
    pub id: &'static str,
    /// English display name.
    pub name: &'static str,
    /// Extra search keywords (English).
    pub keywords: &'static str,
    /// URI or program opened with the default verb.
    pub target: &'static str,
    /// Arguments for program targets (empty for URIs).
    pub args: &'static str,
}

macro_rules! s {
    ($id:expr, $name:expr, $kw:expr, $t:expr) => {
        WinSetting { id: $id, name: $name, keywords: $kw, target: $t, args: "" }
    };
    ($id:expr, $name:expr, $kw:expr, $t:expr, $a:expr) => {
        WinSetting { id: $id, name: $name, keywords: $kw, target: $t, args: $a }
    };
}

/// All settings entries.
pub static SETTINGS: &[WinSetting] = &[
    s!("bluetooth", "Bluetooth & devices", "bluetooth pair headphones mouse keyboard devices", "ms-settings:bluetooth"),
    s!("wifi", "Wi-Fi", "wifi wireless network wlan internet hotspot", "ms-settings:network-wifi"),
    s!("network", "Network & internet", "network ethernet internet status adapter", "ms-settings:network-status"),
    s!("vpn", "VPN", "vpn virtual private network", "ms-settings:network-vpn"),
    s!("proxy", "Proxy", "proxy network", "ms-settings:network-proxy"),
    s!("airplane", "Airplane mode", "airplane flight mode radio", "ms-settings:network-airplanemode"),
    s!("hotspot", "Mobile hotspot", "hotspot tethering share internet", "ms-settings:network-mobilehotspot"),
    s!("display", "Display", "display screen monitor resolution brightness scale scaling hdr", "ms-settings:display"),
    s!("nightlight", "Night light", "night light blue light warm", "ms-settings:nightlight"),
    s!("sound", "Sound", "sound audio volume speakers microphone output input", "ms-settings:sound"),
    s!("notifications", "Notifications", "notifications alerts do not disturb focus", "ms-settings:notifications"),
    s!("focus", "Focus", "focus assist do not disturb quiet hours", "ms-settings:quiethours"),
    s!("power", "Power & battery", "power sleep battery energy saver screen timeout", "ms-settings:powersleep"),
    s!("battery", "Battery saver", "battery saver energy", "ms-settings:batterysaver"),
    s!("storage", "Storage", "storage disk space cleanup storage sense drive", "ms-settings:storagesense"),
    s!("multitasking", "Multitasking", "multitasking snap windows virtual desktops alt tab", "ms-settings:multitasking"),
    s!("clipboard", "Clipboard", "clipboard history copy paste", "ms-settings:clipboard"),
    s!("remotedesktop", "Remote Desktop", "remote desktop rdp", "ms-settings:remotedesktop"),
    s!("about", "About this PC", "about system info pc name specs windows version rename", "ms-settings:about"),
    s!("personalization", "Personalization", "personalization personalize appearance customize", "ms-settings:personalization"),
    s!("background", "Background", "background wallpaper desktop picture", "ms-settings:personalization-background"),
    s!("colors", "Colors", "colors colours dark mode light mode accent theme", "ms-settings:colors"),
    s!("themes", "Themes", "themes theme", "ms-settings:themes"),
    s!("lockscreen", "Lock screen", "lock screen", "ms-settings:lockscreen"),
    s!("start", "Start", "start menu", "ms-settings:personalization-start"),
    s!("taskbar", "Taskbar", "taskbar tray system tray", "ms-settings:taskbar"),
    s!("fonts", "Fonts", "fonts typeface", "ms-settings:fonts"),
    s!("apps", "Installed apps", "installed apps uninstall programs remove add features", "ms-settings:appsfeatures"),
    s!("defaultapps", "Default apps", "default apps browser email associations open with", "ms-settings:defaultapps"),
    s!("startupapps", "Startup apps", "startup apps autostart boot login", "ms-settings:startupapps"),
    s!("optionalfeatures", "Optional features", "optional features", "ms-settings:optionalfeatures"),
    s!("accounts", "Your info", "account user profile picture microsoft account", "ms-settings:yourinfo"),
    s!("signin", "Sign-in options", "sign in password pin windows hello fingerprint face", "ms-settings:signinoptions"),
    s!("family", "Family & other users", "family other users add user", "ms-settings:otherusers"),
    s!("datetime", "Date & time", "date time clock timezone time zone sync", "ms-settings:dateandtime"),
    s!("language", "Language & region", "language region locale format keyboard layout", "ms-settings:regionlanguage"),
    s!("typing", "Typing", "typing autocorrect spelling text suggestions", "ms-settings:typing"),
    s!("gaming", "Gaming", "gaming game mode game bar xbox", "ms-settings:gaming-gamebar"),
    s!("accessibility", "Accessibility", "accessibility ease of access", "ms-settings:easeofaccess"),
    s!("textsize", "Text size", "text size bigger font size accessibility", "ms-settings:easeofaccess-display"),
    s!("magnifier", "Magnifier", "magnifier zoom accessibility", "ms-settings:easeofaccess-magnifier"),
    s!("narrator", "Narrator", "narrator screen reader accessibility", "ms-settings:easeofaccess-narrator"),
    s!("contrast", "Contrast themes", "high contrast themes accessibility", "ms-settings:easeofaccess-highcontrast"),
    s!("mousepointer", "Mouse pointer and touch", "mouse pointer cursor size accessibility", "ms-settings:easeofaccess-mousepointer"),
    s!("mouse", "Mouse", "mouse pointer speed scroll buttons", "ms-settings:mousetouchpad"),
    s!("touchpad", "Touchpad", "touchpad trackpad gestures", "ms-settings:devices-touchpad"),
    s!("keyboard", "Keyboard", "keyboard", "ms-settings:keyboard"),
    s!("printers", "Printers & scanners", "printers scanners print", "ms-settings:printers"),
    s!("camera", "Cameras", "camera webcam", "ms-settings:camera"),
    s!("privacy", "Privacy & security", "privacy security permissions", "ms-settings:privacy"),
    s!("location", "Location", "location gps privacy", "ms-settings:privacy-location"),
    s!("micprivacy", "Microphone privacy", "microphone permissions privacy", "ms-settings:privacy-microphone"),
    s!("camprivacy", "Camera privacy", "camera webcam permissions privacy", "ms-settings:privacy-webcam"),
    s!("windowssecurity", "Windows Security", "windows security defender antivirus virus firewall", "windowsdefender:"),
    s!("update", "Windows Update", "windows update updates upgrade patch", "ms-settings:windowsupdate"),
    s!("updatehistory", "Update history", "update history", "ms-settings:windowsupdate-history"),
    s!("recovery", "Recovery", "recovery reset this pc restore", "ms-settings:recovery"),
    s!("activation", "Activation", "activation product key license", "ms-settings:activation"),
    s!("backup", "Windows Backup", "backup", "ms-settings:backup"),
    s!("troubleshoot", "Troubleshoot", "troubleshoot fix problems", "ms-settings:troubleshoot"),
    s!("developers", "For developers", "developer mode developers sudo", "ms-settings:developers"),
    s!("controlpanel", "Control Panel", "control panel", "control.exe"),
    s!("devicemanager", "Device Manager", "device manager drivers hardware", "devmgmt.msc"),
    s!("diskmanagement", "Disk Management", "disk management partition format volume", "diskmgmt.msc"),
    s!("envvars", "Environment variables", "environment variables path env", "rundll32.exe", "sysdm.cpl,EditEnvironmentVariables"),
    s!("systemprops", "Advanced system settings", "advanced system properties performance virtual memory", "SystemPropertiesAdvanced.exe"),
    s!("powerplans", "Power plans", "power options power plan", "control.exe", "/name Microsoft.PowerOptions"),
    s!("networkconnections", "Network connections", "network adapters connections ncpa", "control.exe", "ncpa.cpl"),
    s!("programs", "Programs and Features", "programs features uninstall classic", "control.exe", "/name Microsoft.ProgramsAndFeatures"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_unique_and_targets_fixed() {
        let mut ids: Vec<_> = SETTINGS.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n);
        for s in SETTINGS {
            assert!(!s.target.contains("{"), "{}", s.id);
            assert!(!s.name.is_empty());
        }
    }

    #[test]
    fn required_pages_present() {
        for id in ["bluetooth", "wifi", "display", "sound", "storage", "personalization", "accessibility", "power", "apps", "update"] {
            assert!(SETTINGS.iter().any(|s| s.id == id), "{id}");
        }
    }
}
