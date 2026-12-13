#[cfg(windows)]
fn convert(ms: u64, local: bool) -> Option<u64> {
    use windows::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, GetDynamicTimeZoneInformation, SystemTimeToFileTime,
            SystemTimeToTzSpecificLocalTimeEx, TzSpecificLocalTimeToSystemTimeEx},
    };
    const EPOCH: u64 = 116_444_736_000_000_000;
    let ticks = EPOCH.checked_add(ms.checked_mul(10_000)?)?;
    let mut file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut from = SYSTEMTIME::default();
    let mut to = SYSTEMTIME::default();
    let mut zone = Default::default();
    unsafe {
        if GetDynamicTimeZoneInformation(&mut zone) == u32::MAX { return None; }
        FileTimeToSystemTime(&file, &mut from).ok()?;
        if local {
            SystemTimeToTzSpecificLocalTimeEx(Some(&zone), &from, &mut to).ok()?;
        } else {
            TzSpecificLocalTimeToSystemTimeEx(Some(&zone), &from, &mut to).ok()?;
        }
        SystemTimeToFileTime(&to, &mut file).ok()?;
    }
    let ticks = (u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime);
    Some(ticks.checked_sub(EPOCH)? / 10_000)
}

#[cfg(not(windows))]
fn convert(ms: u64, local: bool) -> Option<u64> {
    let seconds = (ms / 1000) as libc::time_t;
    let mut calendar: libc::tm = unsafe { std::mem::zeroed() };
    let value = unsafe {
        if local {
            if libc::localtime_r(&seconds, &mut calendar).is_null() { return None; }
            libc::timegm(&mut calendar)
        } else {
            if libc::gmtime_r(&seconds, &mut calendar).is_null() { return None; }
            calendar.tm_isdst = -1;
            libc::mktime(&mut calendar)
        }
    };
    u64::try_from(value).ok()?.checked_mul(1000)?.checked_add(ms % 1000)
}

pub(super) fn to_local(ms: u64) -> Option<u64> { convert(ms, true) }
pub(super) fn to_utc(ms: u64) -> Option<u64> { convert(ms, false) }
