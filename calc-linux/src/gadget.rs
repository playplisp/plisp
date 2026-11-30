//! Getting the logs off the rig with no network (`docs/design/factory-test.md` §23):
//!
//! 1. **A USB stick** in the rig's USB-A port: the bundles are copied to it (`export_to`).
//! 2. **The rig as a USB device** on its second USB-C port (the CM5's USB 2.0 OTG; the 20 W port
//!    is power only, WS-FK agreed 2026-11-29). A computer or a phone on a C-to-C cable sees a
//!    read-only drive holding the bundles, and a serial port for the returns kit (`Gadget`).
//!
//! The gadget is made through the kernel's configfs (`libcomposite`, `dwc2` in peripheral mode),
//! the standard way on a Raspberry Pi. The drive's FAT image is made by `image/rig-drive.sh`
//! (`mkfs.vfat` and `mcopy`), which `plisp-rig` runs before it binds the gadget.
use std::fs;
use std::path::{Path, PathBuf};

/// pid.codes test VID/PID until the rig has its own (WS-FK to register).
pub const VID: &str = "0x1209";
pub const PID: &str = "0x0001";

pub struct Gadget {
    /// `/sys/kernel/config/usb_gadget/plisp-rig` on the rig; a temp folder in tests.
    pub root: PathBuf,
}

impl Gadget {
    /// Write the gadget's configfs tree: one config with a serial port (`acm.usb0`) and a
    /// read-only drive (`mass_storage.usb0`) backed by `drive_image`. Does not bind it.
    pub fn build(&self, serial: &str, drive_image: &Path) -> std::io::Result<()> {
        let r = &self.root;
        let w = |p: &str, v: &str| -> std::io::Result<()> {
            let path = r.join(p);
            if let Some(d) = path.parent() {
                fs::create_dir_all(d)?;
            }
            fs::write(path, v)
        };
        w("idVendor", VID)?;
        w("idProduct", PID)?;
        w("bcdUSB", "0x0200")?;
        w("strings/0x409/manufacturer", "p'lisp")?;
        w("strings/0x409/product", "p'lisp factory rig")?;
        w("strings/0x409/serialnumber", serial)?;
        w("configs/c.1/MaxPower", "100")?;
        w("configs/c.1/strings/0x409/configuration", "logs + serial")?;
        fs::create_dir_all(r.join("functions/acm.usb0"))?;
        w("functions/mass_storage.usb0/stall", "1")?;
        w("functions/mass_storage.usb0/lun.0/ro", "1")?;
        w("functions/mass_storage.usb0/lun.0/removable", "1")?;
        w(
            "functions/mass_storage.usb0/lun.0/file",
            &drive_image.to_string_lossy(),
        )?;
        for f in ["acm.usb0", "mass_storage.usb0"] {
            let link = r.join("configs/c.1").join(f);
            if !link.exists() {
                #[cfg(unix)]
                std::os::unix::fs::symlink(r.join("functions").join(f), &link)?;
            }
        }
        Ok(())
    }

    /// Bind the gadget to the first UDC in `udc_dir` (`/sys/class/udc`). Gives its name, or
    /// `None` when the port has no device controller (the OTG overlay is missing).
    pub fn bind(&self, udc_dir: &Path) -> std::io::Result<Option<String>> {
        let Some(udc) = fs::read_dir(udc_dir)?
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .min()
        else {
            return Ok(None);
        };
        fs::write(self.root.join("UDC"), &udc)?;
        Ok(Some(udc))
    }

    pub fn unbind(&self) -> std::io::Result<()> {
        fs::write(self.root.join("UDC"), "")
    }
}

/// Copy every bundle in `from` to the stick mounted at `stick`, into `plisp-logs/`, skipping
/// those already there with the same size. Gives the names copied.
pub fn export_to(from: &Path, stick: &Path) -> std::io::Result<Vec<String>> {
    let to = stick.join("plisp-logs");
    fs::create_dir_all(&to)?;
    let mut copied = Vec::new();
    let mut names: Vec<_> = fs::read_dir(from)?.flatten().collect();
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".zip") {
            continue;
        }
        let dst = to.join(&name);
        if dst.metadata().ok().map(|m| m.len()) == e.metadata().ok().map(|m| m.len()) {
            continue;
        }
        crate::services::write_atomic(&dst, &fs::read(e.path())?)?;
        copied.push(name);
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn the_gadget_tree_and_a_stick_export() {
        let d = std::env::temp_dir().join(format!("calc-linux-gadget-{}", std::process::id()));
        fs::remove_dir_all(&d).ok();
        let g = Gadget {
            root: d.join("cfg"),
        };
        g.build("RIG-S3-01", Path::new("/var/lib/plisp-rig/drive.img"))
            .unwrap();
        g.build("RIG-S3-01", Path::new("/var/lib/plisp-rig/drive.img"))
            .unwrap(); // again: no error
        assert_eq!(
            fs::read_to_string(d.join("cfg/functions/mass_storage.usb0/lun.0/ro")).unwrap(),
            "1"
        );
        assert!(d.join("cfg/configs/c.1/acm.usb0").exists());
        fs::create_dir_all(d.join("udc/1000480000.usb")).unwrap();
        assert_eq!(
            g.bind(&d.join("udc")).unwrap().as_deref(),
            Some("1000480000.usb")
        );
        fs::create_dir_all(d.join("empty")).unwrap();
        assert_eq!(g.bind(&d.join("empty")).unwrap(), None);

        fs::create_dir_all(d.join("bundles")).unwrap();
        fs::write(d.join("bundles/S3-2026-11-29.zip"), b"zip").unwrap();
        fs::write(d.join("bundles/notes.txt"), b"x").unwrap();
        assert_eq!(
            export_to(&d.join("bundles"), &d.join("stick")).unwrap(),
            vec!["S3-2026-11-29.zip"]
        );
        assert!(
            export_to(&d.join("bundles"), &d.join("stick"))
                .unwrap()
                .is_empty()
        );
    }
}
