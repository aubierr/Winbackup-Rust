//! Détection du type de stockage (HDD/SSD) et de la vitesse réseau pour dimensionner la copie.
//! Sans WMI : un IOCTL direct sur le volume (instantané, pas besoin de droits administrateur).

use crate::util::{is_network_path, wide};
use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{
    PropertyStandardQuery, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR,
    IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageKind {
    Unknown,
    Hdd,
    Ssd,
}

pub fn storage_kind(path: &Path) -> StorageKind {
    if is_network_path(path) {
        return StorageKind::Unknown;
    }
    let s = path.to_string_lossy();
    let b = s.as_bytes();
    if b.len() < 2 || b[1] != b':' || !b[0].is_ascii_alphabetic() {
        return StorageKind::Unknown;
    }
    let vol = format!(r"\\.\{}:", (b[0] as char).to_ascii_uppercase());
    unsafe {
        let h = CreateFileW(
            wide(std::ffi::OsStr::new(&vol)).as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return StorageKind::Unknown;
        }
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut out: DEVICE_SEEK_PENALTY_DESCRIPTOR = std::mem::zeroed();
        let mut returned = 0u32;
        let ok = DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &query as *const _ as *const _,
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            &mut out as *mut _ as *mut _,
            std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        );
        CloseHandle(h);
        if ok == 0 {
            StorageKind::Unknown
        } else if out.IncursSeekPenalty == 0 {
            StorageKind::Ssd
        } else {
            StorageKind::Hdd
        }
    }
}

/// Plus haut débit (bits/s) des cartes réseau actives (hors boucle locale et tunnels). 0 si inconnu.
pub fn link_speed_bps() -> u64 {
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table) != 0 || table.is_null() {
            return 0;
        }
        let n = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), n);
        let mut best = 0u64;
        for r in rows {
            // OperStatus 1 = Up ; Type 24 = boucle locale, 131 = tunnel
            if r.OperStatus == 1 && r.Type != 24 && r.Type != 131 {
                best = best.max(r.TransmitLinkSpeed).min(u64::MAX);
            }
        }
        FreeMibTable(table as *const _);
        best
    }
}

/// Plan de copie : combien de dossiers en parallèle et combien de threads de copie au total.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub parallel_sources: usize,
    pub threads: usize,
}

pub struct Hardware {
    pub involves_network: bool,
    pub link_speed: u64,
    pub local: StorageKind,
    pub cpus: usize,
}

pub fn probe(paths: &[&Path]) -> Hardware {
    let involves_network = paths.iter().any(|p| is_network_path(p));
    let kinds: Vec<StorageKind> = paths
        .iter()
        .filter(|p| !is_network_path(p))
        .map(|p| storage_kind(p))
        .collect();
    let local = if !kinds.is_empty() && kinds.iter().all(|k| *k == StorageKind::Ssd) {
        StorageKind::Ssd
    } else if kinds.contains(&StorageKind::Hdd) {
        StorageKind::Hdd
    } else {
        StorageKind::Unknown
    };
    Hardware {
        involves_network,
        link_speed: if involves_network { link_speed_bps() } else { 0 },
        local,
        cpus: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2),
    }
}

pub fn choose_threads(hw: &Hardware) -> usize {
    let wanted = if hw.involves_network && hw.link_speed > 0 && hw.link_speed < 500_000_000 {
        4 // lien 100 Mb/s : déjà saturé
    } else if hw.local == StorageKind::Ssd && !hw.involves_network {
        16
    } else if hw.involves_network {
        8
    } else {
        8 // HDD ou inconnu : au-delà, les têtes font des allers-retours
    };
    // Petit processeur : pas plus de 4 threads par cœur
    wanted.min((hw.cpus * 4).max(2))
}

pub fn choose_parallel_sources(hw: &Hardware, source_count: usize) -> usize {
    if source_count <= 1 {
        return 1;
    }
    if hw.involves_network && hw.link_speed > 0 && hw.link_speed < 500_000_000 {
        return 1;
    }
    let p = if hw.local == StorageKind::Ssd && !hw.involves_network && hw.cpus >= 4 { 3 } else { 2 };
    p.min(source_count)
}

pub fn make_plan(hw: &Hardware, source_count: usize, forced_parallel: usize, forced_threads: usize) -> Plan {
    let parallel = if forced_parallel > 0 {
        forced_parallel.min(source_count.max(1))
    } else {
        choose_parallel_sources(hw, source_count)
    };
    let threads = if forced_threads > 0 { forced_threads } else { choose_threads(hw) };
    Plan { parallel_sources: parallel.max(1), threads: threads.max(1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hw(net: bool, speed: u64, local: StorageKind, cpus: usize) -> Hardware {
        Hardware { involves_network: net, link_speed: speed, local, cpus }
    }

    #[test]
    fn slow_link_is_single_copy() {
        assert_eq!(choose_parallel_sources(&hw(true, 100_000_000, StorageKind::Unknown, 8), 5), 1);
        assert_eq!(choose_threads(&hw(true, 100_000_000, StorageKind::Unknown, 8)), 4);
    }

    #[test]
    fn ssd_many_cores_three_copies() {
        assert_eq!(choose_parallel_sources(&hw(false, 0, StorageKind::Ssd, 4), 6), 3);
        assert_eq!(choose_parallel_sources(&hw(false, 0, StorageKind::Ssd, 2), 6), 2);
        assert_eq!(choose_parallel_sources(&hw(false, 0, StorageKind::Hdd, 8), 6), 2);
        assert_eq!(choose_parallel_sources(&hw(false, 0, StorageKind::Ssd, 8), 1), 1);
    }

    #[test]
    fn weak_cpu_caps_threads() {
        assert_eq!(choose_threads(&hw(false, 0, StorageKind::Ssd, 2)), 8);
        assert_eq!(choose_threads(&hw(false, 0, StorageKind::Ssd, 8)), 16);
    }
}
