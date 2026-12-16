use crate::host::battery::State;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use std::ptr::NonNull;

const LOW_BATTERY_FINAL: i32 = 3;

pub fn read() -> Result<Option<State>, String> {
    let failed = || "Unable to read the host's internal battery.".to_string();
    // SAFETY: Copy returns a +1 reference or null.
    let info = unsafe { IOPSCopyPowerSourcesInfo().map(|info| CFRetained::from_raw(info)) }
        .ok_or_else(failed)?;
    // SAFETY: As above, for a list of the snapshot's sources.
    let sources =
        unsafe { IOPSCopyPowerSourcesList(&info).map(|sources| CFRetained::from_raw(sources)) }
            .ok_or_else(failed)?;
    for source in sources.iter() {
        // SAFETY: Each listed source names one of the snapshot's descriptions,
        // which this retains before the snapshot goes.
        let Some(source) = (unsafe {
            IOPSGetPowerSourceDescription(&info, &source).map(|source| CFRetained::retain(source))
        }) else {
            continue;
        };
        let get = |key| source.get(&CFString::from_static_str(key));
        let string_is = |key, expected| {
            get(key)?
                .downcast::<CFString>()
                .ok()
                .map(|value| value.to_string() == expected)
        };
        let number = |key| get(key)?.downcast::<CFNumber>().ok()?.as_i64();
        let flag = |key| {
            get(key)
                .and_then(|value| value.downcast::<CFBoolean>().ok())
                .is_some_and(|value| value.as_bool())
        };
        if string_is("Type", "InternalBattery") != Some(true) || !flag("Is Present") {
            continue;
        }
        let power = string_is("Power Source State", "AC Power");
        let capacity = (number("Current Capacity"), number("Max Capacity"));
        if let ((Some(current), Some(maximum)), Some(online)) = (capacity, power)
            && (1..=i64::from(u32::MAX)).contains(&maximum)
            && (0..=maximum).contains(&current)
        {
            let charging = flag("Is Charging");
            let empty = IOPSGetBatteryWarningLevel() == LOW_BATTERY_FINAL;
            return Ok(Some(State::battery(
                (current as u64 * 100 / maximum as u64) as u32,
                online,
                charging,
                empty,
            )));
        }
        return Err(failed());
    }
    Ok(None)
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> Option<NonNull<CFType>>;
    fn IOPSCopyPowerSourcesList(info: &CFType) -> Option<NonNull<CFArray<CFType>>>;
    fn IOPSGetPowerSourceDescription(
        info: &CFType,
        source: &CFType,
    ) -> Option<NonNull<CFDictionary<CFString, CFType>>>;
    safe fn IOPSGetBatteryWarningLevel() -> i32;
}
