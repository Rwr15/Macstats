use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr};
use std::mem;
use std::ptr;
use std::time::Instant;

type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFStringRef = *const c_void;
type CFNumberRef = *const c_void;
type CFBooleanRef = *const c_void;
type CFDataRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFMutableDictionaryRef = *mut c_void;
type CFArrayRef = *const c_void;
type CFTypeID = usize;
type CFIndex = isize;
type IoObjectT = u32;
type MachPortT = u32;
type KernReturnT = i32;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT32_TYPE: CFIndex = 3;
const K_CF_NUMBER_SINT64_TYPE: CFIndex = 4;
const K_IO_MAIN_PORT_DEFAULT: MachPortT = 0;
const K_IOHID_EVENT_TYPE_TEMPERATURE: i64 = 15;
const K_IOHID_EVENT_FIELD_TEMP_LEVEL: u32 = 15 << 16;
const K_IOREPORT_ITER_OK: i32 = 0;

const MIN_VALID_TEMP_C: f64 = -10.0;
const MAX_VALID_TEMP_C: f64 = 150.0;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFAllocatorDefault: CFAllocatorRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;

    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: u32) -> CFIndex;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: u32,
    ) -> u8;
    fn CFStringGetTypeID() -> CFTypeID;

    fn CFNumberCreate(
        alloc: CFAllocatorRef,
        the_type: CFIndex,
        value_ptr: *const c_void,
    ) -> CFNumberRef;
    fn CFNumberGetValue(
        number: CFNumberRef,
        the_type: CFIndex,
        value_ptr: *mut c_void,
    ) -> u8;
    fn CFNumberGetTypeID() -> CFTypeID;

    fn CFBooleanGetValue(boolean: CFBooleanRef) -> u8;
    fn CFBooleanGetTypeID() -> CFTypeID;

    fn CFDataGetLength(the_data: CFDataRef) -> CFIndex;
    fn CFDataGetBytePtr(the_data: CFDataRef) -> *const u8;
    fn CFDataGetTypeID() -> CFTypeID;

    fn CFDictionaryCreate(
        alloc: CFAllocatorRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: CFIndex,
        key_call_backs: *const c_void,
        value_call_backs: *const c_void,
    ) -> CFDictionaryRef;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    fn CFDictionaryGetCount(the_dict: CFDictionaryRef) -> CFIndex;
    fn CFDictionaryGetKeysAndValues(
        the_dict: CFDictionaryRef,
        keys: *mut CFTypeRef,
        values: *mut CFTypeRef,
    );
    fn CFDictionaryGetTypeID() -> CFTypeID;

    fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> CFTypeRef;
    fn CFArrayGetTypeID() -> CFTypeID;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOObjectRelease(object: IoObjectT) -> KernReturnT;
    fn IOIteratorNext(iterator: IoObjectT) -> IoObjectT;
    fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef;
    fn IOServiceGetMatchingService(
        main_port: MachPortT,
        matching: CFDictionaryRef,
    ) -> IoObjectT;
    fn IOServiceGetMatchingServices(
        main_port: MachPortT,
        matching: CFDictionaryRef,
        existing: *mut IoObjectT,
    ) -> KernReturnT;
    fn IORegistryEntryGetName(entry: IoObjectT, name: *mut c_char) -> KernReturnT;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObjectT,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
    fn IORegistryEntryCreateCFProperties(
        entry: IoObjectT,
        properties: *mut CFMutableDictionaryRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> KernReturnT;

    fn IOHIDEventSystemClientCreate(allocator: CFAllocatorRef) -> CFTypeRef;
    fn IOHIDEventSystemClientSetMatching(client: CFTypeRef, matching: CFDictionaryRef);
    fn IOHIDEventSystemClientCopyServices(client: CFTypeRef) -> CFArrayRef;
    fn IOHIDServiceClientCopyProperty(service: CFTypeRef, key: CFStringRef) -> CFTypeRef;
    fn IOHIDServiceClientCopyEvent(
        service: CFTypeRef,
        event_type: i64,
        matching: CFTypeRef,
        options: u32,
    ) -> CFTypeRef;
    fn IOHIDEventGetFloatValue(event: CFTypeRef, field: u32) -> f64;
}

extern "C" {
    static _NSConcreteStackBlock: c_void;
}

/// Owned CoreFoundation reference released automatically on drop.
struct CfObject(CFTypeRef);

impl CfObject {
    fn from_owned(ptr: CFTypeRef) -> Option<Self> {
        (!ptr.is_null()).then_some(Self(ptr))
    }

    fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfObject {
    fn drop(&mut self) {
        // SAFETY: `CfObject` owns a valid non-null CFTypeRef created/copied via CF Create/Copy rule.
        unsafe { CFRelease(self.0) };
    }
}

/// Owned IOKit kernel object handle released automatically on drop.
struct IoObject(IoObjectT);

impl IoObject {
    fn new(handle: IoObjectT) -> Option<Self> {
        (handle != 0).then_some(Self(handle))
    }

    fn raw(&self) -> IoObjectT {
        self.0
    }
}

impl Drop for IoObject {
    fn drop(&mut self) {
        // SAFETY: `IoObject` owns a valid non-zero io_object_t port right.
        unsafe {
            IOObjectRelease(self.0);
        }
    }
}

/// Owned `dlopen` handle closed automatically on drop.
struct DlHandle(*mut c_void);

impl DlHandle {
    fn open(path: &CStr) -> Option<Self> {
        // SAFETY: `path` is a valid NUL-terminated C string.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
        (!handle.is_null()).then_some(Self(handle))
    }

    fn raw_symbol(&self, name: &CStr) -> Option<*mut c_void> {
        // SAFETY: `self.0` is an open dlopen handle and `name` is NUL-terminated.
        let sym = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        (!sym.is_null()).then_some(sym)
    }
}

impl Drop for DlHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` was opened via `dlopen` and is dropped after any dependent symbols/CF objects.
        unsafe {
            libc::dlclose(self.0);
        }
    }
}

fn cf_string(text: &CStr) -> Option<CfObject> {
    // SAFETY: `kCFAllocatorDefault` is valid and `text` is NUL-terminated UTF-8.
    let ptr = unsafe {
        CFStringCreateWithCString(kCFAllocatorDefault, text.as_ptr(), K_CF_STRING_ENCODING_UTF8)
    };
    CfObject::from_owned(ptr)
}

fn cf_i32(value: i32) -> Option<CfObject> {
    // SAFETY: `value` outlives the call and `CFNumberCreate` copies the integer payload.
    let ptr = unsafe {
        CFNumberCreate(
            kCFAllocatorDefault,
            K_CF_NUMBER_SINT32_TYPE,
            ptr::addr_of!(value).cast::<c_void>(),
        )
    };
    CfObject::from_owned(ptr)
}

fn cf_dict_from_pairs(pairs: &[(&CfObject, &CfObject)]) -> Option<CfObject> {
    let keys: Vec<CFTypeRef> = pairs.iter().map(|(k, _)| k.as_ptr()).collect();
    let vals: Vec<CFTypeRef> = pairs.iter().map(|(_, v)| v.as_ptr()).collect();
    // SAFETY: Arrays have equal length `pairs.len()` and contain valid CF objects retained by CFDictionaryCreate.
    let dict = unsafe {
        CFDictionaryCreate(
            kCFAllocatorDefault,
            keys.as_ptr(),
            vals.as_ptr(),
            pairs.len() as CFIndex,
            ptr::addr_of!(kCFTypeDictionaryKeyCallBacks),
            ptr::addr_of!(kCFTypeDictionaryValueCallBacks),
        )
    };
    CfObject::from_owned(dict)
}

fn cf_string_to_rust(cf: CFTypeRef) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `cf` is a valid non-null CFTypeRef; type ID is checked before string calls.
    unsafe {
        if CFGetTypeID(cf) != CFStringGetTypeID() {
            return None;
        }
        let len = CFStringGetLength(cf);
        let max_size = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
        if max_size <= 0 {
            return None;
        }
        let mut buf = vec![0u8; max_size as usize];
        let ok = CFStringGetCString(
            cf,
            buf.as_mut_ptr().cast::<c_char>(),
            max_size,
            K_CF_STRING_ENCODING_UTF8,
        );
        if ok == 0 {
            return None;
        }
        let cstr = CStr::from_bytes_until_nul(&buf).ok()?;
        Some(cstr.to_string_lossy().into_owned())
    }
}

fn cf_number_i64(cf: CFTypeRef) -> Option<i64> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: Type ID is verified as CFNumber before calling CFNumberGetValue.
    unsafe {
        if CFGetTypeID(cf) != CFNumberGetTypeID() {
            return None;
        }
        let mut value: i64 = 0;
        let ok = CFNumberGetValue(
            cf,
            K_CF_NUMBER_SINT64_TYPE,
            ptr::addr_of_mut!(value).cast::<c_void>(),
        );
        (ok != 0).then_some(value)
    }
}

fn cf_bool(cf: CFTypeRef) -> Option<bool> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: Type ID is verified as CFBoolean before calling CFBooleanGetValue.
    unsafe {
        if CFGetTypeID(cf) != CFBooleanGetTypeID() {
            return None;
        }
        Some(CFBooleanGetValue(cf) != 0)
    }
}

fn cf_data_bytes<'a>(cf: CFTypeRef) -> Option<&'a [u8]> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: Type ID is verified as CFData and returned slice borrows the immutable CFData buffer.
    unsafe {
        if CFGetTypeID(cf) != CFDataGetTypeID() {
            return None;
        }
        let len = CFDataGetLength(cf);
        let ptr = CFDataGetBytePtr(cf);
        if len <= 0 || ptr.is_null() {
            return None;
        }
        Some(std::slice::from_raw_parts(ptr, len as usize))
    }
}

fn is_cf_dict(cf: CFTypeRef) -> bool {
    !cf.is_null() && unsafe { CFGetTypeID(cf) == CFDictionaryGetTypeID() }
}

fn is_cf_array(cf: CFTypeRef) -> bool {
    !cf.is_null() && unsafe { CFGetTypeID(cf) == CFArrayGetTypeID() }
}

fn dict_get_value(dict: CFTypeRef, key: &CStr) -> CFTypeRef {
    if !is_cf_dict(dict) {
        return ptr::null();
    }
    let Some(cf_key) = cf_string(key) else {
        return ptr::null();
    };
    // SAFETY: `dict` is a verified CFDictionary and `cf_key` is a valid CFString.
    unsafe { CFDictionaryGetValue(dict, cf_key.as_ptr()) }
}

fn dict_get_i64(dict: CFTypeRef, key: &CStr) -> Option<i64> {
    cf_number_i64(dict_get_value(dict, key))
}

fn dict_get_bool(dict: CFTypeRef, key: &CStr) -> Option<bool> {
    cf_bool(dict_get_value(dict, key))
}

fn dict_get_string(dict: CFTypeRef, key: &CStr) -> Option<String> {
    cf_string_to_rust(dict_get_value(dict, key))
}

fn dict_to_i64_map(dict: CFTypeRef) -> Option<BTreeMap<String, i64>> {
    if !is_cf_dict(dict) {
        return None;
    }
    // SAFETY: `dict` is verified as CFDictionary; keys and values buffers are sized to its count.
    let count = unsafe { CFDictionaryGetCount(dict) };
    if count <= 0 {
        return None;
    }
    let mut keys: Vec<CFTypeRef> = vec![ptr::null(); count as usize];
    let mut vals: Vec<CFTypeRef> = vec![ptr::null(); count as usize];
    unsafe { CFDictionaryGetKeysAndValues(dict, keys.as_mut_ptr(), vals.as_mut_ptr()) };

    let mut map = BTreeMap::new();
    for (k, v) in keys.into_iter().zip(vals) {
        let Some(name) = cf_string_to_rust(k) else {
            continue;
        };
        if let Some(num) = cf_number_i64(v) {
            map.insert(name, num);
        } else if let Some(b) = cf_bool(v) {
            map.insert(name, i64::from(b));
        }
    }
    (!map.is_empty()).then_some(map)
}

fn matching_services(class_name: &CStr) -> Option<IoObject> {
    // SAFETY: `IOServiceGetMatchingServices` consumes the matching dictionary returned by `IOServiceMatching`.
    let matching = unsafe { IOServiceMatching(class_name.as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let mut iter: IoObjectT = 0;
    let kr = unsafe { IOServiceGetMatchingServices(K_IO_MAIN_PORT_DEFAULT, matching, &mut iter) };
    if kr != 0 {
        return None;
    }
    IoObject::new(iter)
}

fn registry_property(entry: IoObjectT, key: &CStr) -> Option<CfObject> {
    let cf_key = cf_string(key)?;
    // SAFETY: `entry` is a valid io_object_t and `cf_key` is a valid CFString.
    let prop = unsafe { IORegistryEntryCreateCFProperty(entry, cf_key.as_ptr(), kCFAllocatorDefault, 0) };
    CfObject::from_owned(prop)
}

/// Power and clock readings parsed from `IOReport` deltas.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IoReportReading {
    pub cpu_watts: Option<f32>,
    pub gpu_watts: Option<f32>,
    pub gpu_freq_mhz: Option<u32>,
    pub p_core_freq_mhz: Option<u32>,
    pub e_core_freq_mhz: Option<u32>,
}

type FnCopyChannelsInGroup =
    unsafe extern "C" fn(CFStringRef, CFStringRef, u64, u64, u64) -> CFMutableDictionaryRef;
type FnMergeChannels =
    unsafe extern "C" fn(CFMutableDictionaryRef, CFMutableDictionaryRef, CFTypeRef);
type FnCreateSubscription = unsafe extern "C" fn(
    *const c_void,
    CFMutableDictionaryRef,
    *mut CFMutableDictionaryRef,
    u64,
    CFTypeRef,
) -> CFTypeRef;
type FnCreateSamples =
    unsafe extern "C" fn(CFTypeRef, CFMutableDictionaryRef, CFTypeRef) -> CFDictionaryRef;
type FnCreateSamplesDelta =
    unsafe extern "C" fn(CFDictionaryRef, CFDictionaryRef, CFTypeRef) -> CFDictionaryRef;
type FnIterate = unsafe extern "C" fn(CFDictionaryRef, *mut c_void);
type FnChannelGetStr = unsafe extern "C" fn(CFDictionaryRef) -> CFStringRef;
type FnSimpleGetInt = unsafe extern "C" fn(CFDictionaryRef, i32) -> i64;
type FnStateGetCount = unsafe extern "C" fn(CFDictionaryRef) -> i32;
type FnStateGetName = unsafe extern "C" fn(CFDictionaryRef, i32) -> CFStringRef;
type FnStateGetResidency = unsafe extern "C" fn(CFDictionaryRef, i32) -> i64;

struct IoReportFns {
    copy_channels: FnCopyChannelsInGroup,
    merge_channels: Option<FnMergeChannels>,
    create_subscription: FnCreateSubscription,
    create_samples: FnCreateSamples,
    create_samples_delta: FnCreateSamplesDelta,
    iterate: FnIterate,
    get_group: Option<FnChannelGetStr>,
    get_subgroup: Option<FnChannelGetStr>,
    get_channel_name: Option<FnChannelGetStr>,
    get_unit_label: Option<FnChannelGetStr>,
    simple_get_int: Option<FnSimpleGetInt>,
    state_get_count: Option<FnStateGetCount>,
    state_get_name: Option<FnStateGetName>,
    state_get_residency: Option<FnStateGetResidency>,
}

unsafe fn load_fn<T: Copy>(handle: &DlHandle, name: &CStr) -> Option<T> {
    let ptr = handle.raw_symbol(name)?;
    debug_assert_eq!(mem::size_of::<T>(), mem::size_of::<*mut c_void>());
    // SAFETY: Callers pass `extern "C" fn` pointer types matching the resolved dylib symbol.
    Some(mem::transmute_copy(&ptr))
}

impl IoReportFns {
    fn load(handle: &DlHandle) -> Option<Self> {
        // SAFETY: Symbol names match libIOReport.dylib C ABI signatures.
        unsafe {
            Some(Self {
                copy_channels: load_fn(handle, c"IOReportCopyChannelsInGroup")?,
                merge_channels: load_fn(handle, c"IOReportMergeChannels"),
                create_subscription: load_fn(handle, c"IOReportCreateSubscription")?,
                create_samples: load_fn(handle, c"IOReportCreateSamples")?,
                create_samples_delta: load_fn(handle, c"IOReportCreateSamplesDelta")?,
                iterate: load_fn(handle, c"IOReportIterate")?,
                get_group: load_fn(handle, c"IOReportChannelGetGroup"),
                get_subgroup: load_fn(handle, c"IOReportChannelGetSubGroup"),
                get_channel_name: load_fn(handle, c"IOReportChannelGetChannelName"),
                get_unit_label: load_fn(handle, c"IOReportChannelGetUnitLabel"),
                simple_get_int: load_fn(handle, c"IOReportSimpleGetIntegerValue"),
                state_get_count: load_fn(handle, c"IOReportStateGetCount"),
                state_get_name: load_fn(handle, c"IOReportStateGetNameForIndex"),
                state_get_residency: load_fn(handle, c"IOReportStateGetResidency"),
            })
        }
    }
}

#[derive(Default)]
struct DvfsTables {
    e_core_mhz: Vec<Option<u32>>,
    p_core_mhz: Vec<Option<u32>>,
    gpu_mhz: Vec<Option<u32>>,
}

/// Parses 8-byte `(freq_hz: u32 LE, voltage_mv: u32 LE)` DVFS entries into MHz.
///
/// Leading `0 Hz` entries (e.g. `OFF` at index 0 of `voltage-states9`) are skipped so
/// index 0 aligns with the first active P-state; interior `0 Hz` placeholders are kept
/// as `None` to prevent shifting subsequent state indices.
fn parse_voltage_states_mhz(bytes: &[u8]) -> Vec<Option<u32>> {
    bytes
        .chunks_exact(8)
        .map(|chunk| u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) / 1_000_000)
        .skip_while(|&mhz| mhz == 0)
        .map(|mhz| (mhz > 0).then_some(mhz))
        .collect()
}

fn read_dvfs_tables() -> DvfsTables {
    let mut tables = DvfsTables::default();
    let Some(iter) = matching_services(c"AppleARMIODevice") else {
        return tables;
    };
    loop {
        let Some(service) = IoObject::new(unsafe { IOIteratorNext(iter.raw()) }) else {
            break;
        };
        let mut name_buf = [0 as c_char; 128];
        if unsafe { IORegistryEntryGetName(service.raw(), name_buf.as_mut_ptr()) } != 0 {
            continue;
        }
        let Ok(name) = unsafe { CStr::from_ptr(name_buf.as_ptr()) }.to_str() else {
            continue;
        };
        if name != "pmgr" {
            continue;
        }
        if let Some(prop) = registry_property(service.raw(), c"voltage-states1-sram") {
            if let Some(bytes) = cf_data_bytes(prop.as_ptr()) {
                tables.e_core_mhz = parse_voltage_states_mhz(bytes);
            }
        }
        if let Some(prop) = registry_property(service.raw(), c"voltage-states5-sram") {
            if let Some(bytes) = cf_data_bytes(prop.as_ptr()) {
                tables.p_core_mhz = parse_voltage_states_mhz(bytes);
            }
        }
        let gpu_prop = registry_property(service.raw(), c"voltage-states9")
            .or_else(|| registry_property(service.raw(), c"voltage-states9-sram"));
        if let Some(prop) = gpu_prop {
            if let Some(bytes) = cf_data_bytes(prop.as_ptr()) {
                tables.gpu_mhz = parse_voltage_states_mhz(bytes);
            }
        }
        break;
    }
    tables
}

struct IoReportAccum<'a> {
    fns: &'a IoReportFns,
    dvfs: &'a DvfsTables,
    cpu_joules: Option<f64>,
    cpu_cluster_joules: f64,
    saw_cpu_cluster: bool,
    gpu_joules: Option<f64>,
    p_freq_weighted: f64,
    p_residency: f64,
    e_freq_weighted: f64,
    e_residency: f64,
    gpu_freq_weighted: f64,
    gpu_residency: f64,
}

#[repr(C)]
struct BlockDescriptor {
    reserved: usize,
    size: usize,
}

#[repr(C)]
struct IoReportBlock<'a> {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*mut IoReportBlock<'a>, CFDictionaryRef) -> i32,
    descriptor: *const BlockDescriptor,
    accum: *mut IoReportAccum<'a>,
}

static IOREPORT_BLOCK_DESCRIPTOR: BlockDescriptor = BlockDescriptor {
    reserved: 0,
    size: mem::size_of::<IoReportBlock<'static>>(),
};

unsafe extern "C" fn ioreport_iter_cb<'a>(
    block: *mut IoReportBlock<'a>,
    sample: CFDictionaryRef,
) -> i32 {
    if block.is_null() || sample.is_null() {
        return K_IOREPORT_ITER_OK;
    }
    let accum = &mut *(*block).accum;
    process_ioreport_sample(accum, sample);
    K_IOREPORT_ITER_OK
}

fn energy_to_joules(raw_value: i64, unit: &str) -> Option<f64> {
    if raw_value < 0 {
        return None;
    }
    let v = raw_value as f64;
    let scale = match unit.trim() {
        "nJ" => 1e-9,
        "uJ" | "µJ" => 1e-6,
        "mJ" => 1e-3,
        "J" => 1.0,
        _ => return None,
    };
    Some(v * scale)
}

fn is_idle_state(name: &str) -> bool {
    matches!(name.trim().to_ascii_uppercase().as_str(), "IDLE" | "DOWN" | "OFF")
}

fn parse_freq_state_mhz(
    state_name: &str,
    active_index: usize,
    table: &[Option<u32>],
) -> Option<f64> {
    if let Ok(mhz) = state_name.trim().parse::<f64>() {
        if mhz > 0.0 {
            return Some(mhz);
        }
    }
    table.get(active_index).copied().flatten().map(|mhz| mhz as f64)
}

fn accumulate_state_residency(
    states: impl IntoIterator<Item = (Option<String>, i64)>,
    table: &[Option<u32>],
    weighted_sum: &mut f64,
    total_residency: &mut f64,
) {
    let mut active_idx = 0usize;
    for (name, residency) in states {
        if let Some(ref s) = name {
            if is_idle_state(s) {
                continue;
            }
            if residency > 0 {
                if let Some(mhz) = parse_freq_state_mhz(s, active_idx, table) {
                    let weight = residency as f64;
                    *weighted_sum += mhz * weight;
                    *total_residency += weight;
                }
            }
        }
        // Keep positional alignment with the DVFS table even when a non-idle state is unnamed.
        active_idx += 1;
    }
}

fn accumulate_residency_freq(
    fns: &IoReportFns,
    sample: CFDictionaryRef,
    table: &[Option<u32>],
    weighted_sum: &mut f64,
    total_residency: &mut f64,
) {
    let (Some(get_count), Some(get_name), Some(get_res)) =
        (fns.state_get_count, fns.state_get_name, fns.state_get_residency)
    else {
        return;
    };
    let count = unsafe { get_count(sample) };
    if count <= 0 {
        return;
    }
    let states = (0..count).map(|idx| {
        let name = cf_string_to_rust(unsafe { get_name(sample, idx) });
        let residency = unsafe { get_res(sample, idx) };
        (name, residency)
    });
    accumulate_state_residency(states, table, weighted_sum, total_residency);
}

fn process_ioreport_sample(accum: &mut IoReportAccum<'_>, sample: CFDictionaryRef) {
    let fns = accum.fns;
    let group = fns
        .get_group
        .and_then(|f| cf_string_to_rust(unsafe { f(sample) }))
        .unwrap_or_default();
    let subgroup = fns
        .get_subgroup
        .and_then(|f| cf_string_to_rust(unsafe { f(sample) }))
        .unwrap_or_default();
    let channel = fns
        .get_channel_name
        .and_then(|f| cf_string_to_rust(unsafe { f(sample) }))
        .unwrap_or_default();

    if group == "Energy Model" {
        let (Some(get_int), Some(get_unit)) = (fns.simple_get_int, fns.get_unit_label) else {
            return;
        };
        let unit = cf_string_to_rust(unsafe { get_unit(sample) }).unwrap_or_default();
        let raw = unsafe { get_int(sample, 0) };
        let Some(joules) = energy_to_joules(raw, &unit) else {
            return;
        };
        if channel == "CPU Energy" {
            accum.cpu_joules = Some(joules);
        } else if channel == "GPU Energy" {
            accum.gpu_joules = Some(joules);
        } else if channel == "ECPU" || channel == "PCPU" {
            accum.cpu_cluster_joules += joules;
            accum.saw_cpu_cluster = true;
        }
        return;
    }

    if group == "CPU Stats" && subgroup.contains("Performance States") {
        if channel.starts_with("ECPU") {
            accumulate_residency_freq(
                fns,
                sample,
                &accum.dvfs.e_core_mhz,
                &mut accum.e_freq_weighted,
                &mut accum.e_residency,
            );
        } else if channel.starts_with("PCPU") {
            accumulate_residency_freq(
                fns,
                sample,
                &accum.dvfs.p_core_mhz,
                &mut accum.p_freq_weighted,
                &mut accum.p_residency,
            );
        }
        return;
    }

    if group == "GPU Stats" && subgroup.contains("Performance States") && channel == "GPUPH" {
        accumulate_residency_freq(
            fns,
            sample,
            &accum.dvfs.gpu_mhz,
            &mut accum.gpu_freq_weighted,
            &mut accum.gpu_residency,
        );
    }
}

const MIN_WATTS_ELAPSED_SECS: f64 = 0.05;

fn compute_watts(joules: Option<f64>, elapsed_secs: f64, allow_zero: bool) -> Option<f32> {
    if !elapsed_secs.is_finite() || elapsed_secs < MIN_WATTS_ELAPSED_SECS {
        return None;
    }
    let w = joules? / elapsed_secs;
    let valid = if allow_zero { w >= 0.0 } else { w > 0.0 };
    (w.is_finite() && valid).then_some(w as f32)
}

fn finish_weighted_freq(weighted: f64, total: f64) -> Option<u32> {
    if total <= 0.0 || !weighted.is_finite() {
        return None;
    }
    let avg = weighted / total;
    (avg.is_finite() && avg > 0.0).then_some(avg.round() as u32)
}

/// Dynamically loaded `libIOReport.dylib` sampling session.
///
/// Field drop order matters: CF objects are released before `_dylib` is closed.
pub struct IoReportSession {
    sub: CfObject,
    subbed_channels: CfObject,
    prev_sample: CfObject,
    prev_time: Instant,
    fns: IoReportFns,
    dvfs: DvfsTables,
    _dylib: DlHandle,
}

// SAFETY: Session is moved as sole owner to the polling thread and accessed via `&mut self`.
unsafe impl Send for IoReportSession {}

impl IoReportSession {
    /// Opens the default `/usr/lib/libIOReport.dylib` session.
    pub fn open() -> Option<Self> {
        Self::open_from_path(c"/usr/lib/libIOReport.dylib")
    }

    /// Opens an `IOReport` session from an explicit dylib path.
    pub fn open_from_path(dylib_path: &CStr) -> Option<Self> {
        let dylib = DlHandle::open(dylib_path)?;
        let fns = IoReportFns::load(&dylib)?;

        let energy_group = cf_string(c"Energy Model")?;
        let channels = CfObject::from_owned(unsafe {
            (fns.copy_channels)(energy_group.as_ptr(), ptr::null(), 0, 0, 0)
        })?;

        if let Some(merge) = fns.merge_channels {
            for (group_name, subgroup_name) in [
                (c"CPU Stats", c"CPU Core Performance States"),
                (c"GPU Stats", c"GPU Performance States"),
            ] {
                if let (Some(group), Some(subgroup)) =
                    (cf_string(group_name), cf_string(subgroup_name))
                {
                    if let Some(extra) = CfObject::from_owned(unsafe {
                        (fns.copy_channels)(group.as_ptr(), subgroup.as_ptr(), 0, 0, 0)
                    }) {
                        unsafe {
                            merge(
                                channels.as_ptr().cast_mut(),
                                extra.as_ptr().cast_mut(),
                                ptr::null(),
                            );
                        }
                    }
                }
            }
        }

        let mut subbed_ptr: CFMutableDictionaryRef = ptr::null_mut();
        let sub = CfObject::from_owned(unsafe {
            (fns.create_subscription)(
                ptr::null(),
                channels.as_ptr().cast_mut(),
                &mut subbed_ptr,
                0,
                ptr::null(),
            )
        })?;
        let subbed_channels = CfObject::from_owned(subbed_ptr)?;

        let prev_sample = CfObject::from_owned(unsafe {
            (fns.create_samples)(sub.as_ptr(), subbed_channels.as_ptr().cast_mut(), ptr::null())
        })?;
        let prev_time = Instant::now();
        let dvfs = read_dvfs_tables();

        Some(Self {
            sub,
            subbed_channels,
            prev_sample,
            prev_time,
            fns,
            dvfs,
            _dylib: dylib,
        })
    }

    /// Computes energy and frequency deltas since the previous sample.
    pub fn sample(&mut self) -> Option<IoReportReading> {
        let curr_sample = CfObject::from_owned(unsafe {
            (self.fns.create_samples)(
                self.sub.as_ptr(),
                self.subbed_channels.as_ptr().cast_mut(),
                ptr::null(),
            )
        })?;
        let now = Instant::now();
        let elapsed_secs = now.duration_since(self.prev_time).as_secs_f64();

        let delta = CfObject::from_owned(unsafe {
            (self.fns.create_samples_delta)(
                self.prev_sample.as_ptr(),
                curr_sample.as_ptr(),
                ptr::null(),
            )
        });
        self.prev_sample = curr_sample;
        self.prev_time = now;

        let delta = delta?;
        if elapsed_secs <= 0.0 {
            return None;
        }

        let mut accum = IoReportAccum {
            fns: &self.fns,
            dvfs: &self.dvfs,
            cpu_joules: None,
            cpu_cluster_joules: 0.0,
            saw_cpu_cluster: false,
            gpu_joules: None,
            p_freq_weighted: 0.0,
            p_residency: 0.0,
            e_freq_weighted: 0.0,
            e_residency: 0.0,
            gpu_freq_weighted: 0.0,
            gpu_residency: 0.0,
        };

        let mut block = IoReportBlock {
            isa: ptr::addr_of!(_NSConcreteStackBlock).cast::<c_void>(),
            flags: 0,
            reserved: 0,
            invoke: ioreport_iter_cb,
            descriptor: &IOREPORT_BLOCK_DESCRIPTOR,
            accum: &mut accum,
        };
        // SAFETY: `block` lives for the entire synchronous `IOReportIterate` call and uses the
        // standard Clang stack-block layout.
        unsafe {
            (self.fns.iterate)(delta.as_ptr(), ptr::addr_of_mut!(block).cast::<c_void>());
        }

        let cpu_j = accum
            .cpu_joules
            .or_else(|| accum.saw_cpu_cluster.then_some(accum.cpu_cluster_joules));
        let cpu_watts = compute_watts(cpu_j, elapsed_secs, false);
        let gpu_watts = compute_watts(accum.gpu_joules, elapsed_secs, true);

        Some(IoReportReading {
            cpu_watts,
            gpu_watts,
            gpu_freq_mhz: finish_weighted_freq(accum.gpu_freq_weighted, accum.gpu_residency),
            p_core_freq_mhz: finish_weighted_freq(accum.p_freq_weighted, accum.p_residency),
            e_core_freq_mhz: finish_weighted_freq(accum.e_freq_weighted, accum.e_residency),
        })
    }
}

/// Die temperature averages from `IOHIDEventSystem`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ThermalReading {
    pub cpu_celsius: Option<f32>,
    pub gpu_celsius: Option<f32>,
}

/// Handle to `IOHIDEventSystemClient` for Apple Silicon temperature sensors.
pub struct ThermalReader {
    client: CfObject,
}

// SAFETY: Unscheduled `IOHIDEventSystemClientRef` is moved as sole owner to the collector thread.
unsafe impl Send for ThermalReader {}

fn average_temps(sum: f64, count: usize) -> Option<f32> {
    if count == 0 {
        return None;
    }
    let avg = (sum / count as f64) as f32;
    (avg.is_finite() && (MIN_VALID_TEMP_C as f32..=MAX_VALID_TEMP_C as f32).contains(&avg))
        .then_some(avg)
}

impl ThermalReader {
    /// Creates an `IOHIDEventSystemClient` scoped to vendor temperature sensors.
    pub fn open() -> Option<Self> {
        let client = CfObject::from_owned(unsafe {
            IOHIDEventSystemClientCreate(kCFAllocatorDefault)
        })?;
        let page_key = cf_string(c"PrimaryUsagePage")?;
        let page_val = cf_i32(0xff00)?;
        let usage_key = cf_string(c"PrimaryUsage")?;
        let usage_val = cf_i32(5)?;
        let matching = cf_dict_from_pairs(&[(&page_key, &page_val), (&usage_key, &usage_val)])?;
        unsafe {
            IOHIDEventSystemClientSetMatching(client.as_ptr(), matching.as_ptr());
        }
        Some(Self { client })
    }

    /// Reads averaged CPU and GPU die temperatures when exposed by the hardware.
    pub fn read(&self) -> ThermalReading {
        let Some(services) = CfObject::from_owned(unsafe {
            IOHIDEventSystemClientCopyServices(self.client.as_ptr())
        }) else {
            return ThermalReading::default();
        };
        if !is_cf_array(services.as_ptr()) {
            return ThermalReading::default();
        }
        let Some(product_key) = cf_string(c"Product") else {
            return ThermalReading::default();
        };

        let count = unsafe { CFArrayGetCount(services.as_ptr()) };
        let mut cpu_sum = 0.0;
        let mut cpu_count = 0usize;
        let mut gpu_sum = 0.0;
        let mut gpu_count = 0usize;

        for idx in 0..count {
            let service = unsafe { CFArrayGetValueAtIndex(services.as_ptr(), idx) };
            if service.is_null() {
                continue;
            }
            let Some(product_cf) = CfObject::from_owned(unsafe {
                IOHIDServiceClientCopyProperty(service, product_key.as_ptr())
            }) else {
                continue;
            };
            let Some(product) = cf_string_to_rust(product_cf.as_ptr()) else {
                continue;
            };
            let lower = product.to_ascii_lowercase();
            if lower.contains("tcal") {
                continue;
            }

            let is_gpu = lower.contains("gpu") || lower.contains("gacc") || lower.contains("agx");
            let is_cpu = lower.contains("pacc")
                || lower.contains("eacc")
                || lower.contains("tdie")
                || lower.contains("cpu");
            if !is_gpu && !is_cpu {
                continue;
            }

            let Some(event) = CfObject::from_owned(unsafe {
                IOHIDServiceClientCopyEvent(
                    service,
                    K_IOHID_EVENT_TYPE_TEMPERATURE,
                    ptr::null(),
                    0,
                )
            }) else {
                continue;
            };
            let temp = unsafe { IOHIDEventGetFloatValue(event.as_ptr(), K_IOHID_EVENT_FIELD_TEMP_LEVEL) };
            if !temp.is_finite()
                || temp == 0.0
                || !(MIN_VALID_TEMP_C..=MAX_VALID_TEMP_C).contains(&temp)
            {
                continue;
            }

            if is_gpu {
                gpu_sum += temp;
                gpu_count += 1;
            } else {
                cpu_sum += temp;
                cpu_count += 1;
            }
        }

        ThermalReading {
            cpu_celsius: average_temps(cpu_sum, cpu_count),
            gpu_celsius: average_temps(gpu_sum, gpu_count),
        }
    }
}

/// Raw fields extracted from the `AppleSmartBattery` IORegistry dictionary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawBatteryDict {
    pub current_capacity: Option<i64>,
    pub max_capacity: Option<i64>,
    pub design_capacity: Option<i64>,
    pub raw_current_capacity: Option<i64>,
    pub raw_max_capacity: Option<i64>,
    pub voltage_mv: Option<i64>,
    pub amperage_ma: Option<i64>,
    pub cycle_count: Option<i64>,
    pub temperature_centi_c: Option<i64>,
    pub time_remaining_mins: Option<i64>,
    pub is_charging: Option<bool>,
    pub external_connected: Option<bool>,
    pub fully_charged: Option<bool>,
    pub device_name: Option<String>,
}

/// Reads integer properties from `IOAccelerator`'s `PerformanceStatistics` dictionary.
pub fn read_agx_performance_stats() -> Option<BTreeMap<String, i64>> {
    let iter = matching_services(c"IOAccelerator")?;
    loop {
        let service = IoObject::new(unsafe { IOIteratorNext(iter.raw()) })?;
        let Some(stats) = registry_property(service.raw(), c"PerformanceStatistics") else {
            continue;
        };
        if let Some(map) = dict_to_i64_map(stats.as_ptr()) {
            return Some(map);
        }
    }
}

/// Sums `(read_bytes, write_bytes)` across all `IOBlockStorageDriver` `Statistics` dictionaries.
pub fn read_disk_io_totals() -> Option<(u64, u64)> {
    let iter = matching_services(c"IOBlockStorageDriver")?;
    let mut total_read: u64 = 0;
    let mut total_write: u64 = 0;
    let mut found_any = false;

    loop {
        let Some(service) = IoObject::new(unsafe { IOIteratorNext(iter.raw()) }) else {
            break;
        };
        let Some(stats) = registry_property(service.raw(), c"Statistics") else {
            continue;
        };
        let read_bytes = dict_get_i64(stats.as_ptr(), c"Bytes (Read)");
        let write_bytes = dict_get_i64(stats.as_ptr(), c"Bytes (Write)");
        if read_bytes.is_some() || write_bytes.is_some() {
            found_any = true;
            total_read = total_read.saturating_add(read_bytes.unwrap_or(0).max(0) as u64);
            total_write = total_write.saturating_add(write_bytes.unwrap_or(0).max(0) as u64);
        }
    }

    found_any.then_some((total_read, total_write))
}

/// Reads raw telemetry properties from `AppleSmartBattery`, if present.
pub fn read_apple_smart_battery() -> Option<RawBatteryDict> {
    // SAFETY: `IOServiceGetMatchingService` consumes the dictionary returned by `IOServiceMatching`.
    let matching = unsafe { IOServiceMatching(c"AppleSmartBattery".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let service = IoObject::new(unsafe {
        IOServiceGetMatchingService(K_IO_MAIN_PORT_DEFAULT, matching)
    })?;

    let mut props_ptr: CFMutableDictionaryRef = ptr::null_mut();
    let kr = unsafe {
        IORegistryEntryCreateCFProperties(service.raw(), &mut props_ptr, kCFAllocatorDefault, 0)
    };
    if kr != 0 {
        return None;
    }
    let props = CfObject::from_owned(props_ptr)?;
    let dict = props.as_ptr();
    if !is_cf_dict(dict) {
        return None;
    }

    let battery_data = dict_get_value(dict, c"BatteryData");

    Some(RawBatteryDict {
        current_capacity: dict_get_i64(dict, c"CurrentCapacity")
            .or_else(|| dict_get_i64(battery_data, c"CurrentCapacity")),
        max_capacity: dict_get_i64(dict, c"MaxCapacity")
            .or_else(|| dict_get_i64(battery_data, c"MaxCapacity")),
        design_capacity: dict_get_i64(dict, c"DesignCapacity")
            .or_else(|| dict_get_i64(battery_data, c"DesignCapacity")),
        raw_current_capacity: dict_get_i64(dict, c"AppleRawCurrentCapacity")
            .or_else(|| dict_get_i64(battery_data, c"AppleRawCurrentCapacity")),
        raw_max_capacity: dict_get_i64(dict, c"AppleRawMaxCapacity")
            .or_else(|| dict_get_i64(battery_data, c"AppleRawMaxCapacity")),
        voltage_mv: dict_get_i64(dict, c"Voltage"),
        amperage_ma: dict_get_i64(dict, c"Amperage")
            .or_else(|| dict_get_i64(dict, c"InstantAmperage")),
        cycle_count: dict_get_i64(dict, c"CycleCount"),
        temperature_centi_c: dict_get_i64(dict, c"Temperature"),
        time_remaining_mins: dict_get_i64(dict, c"TimeRemaining"),
        is_charging: dict_get_bool(dict, c"IsCharging"),
        external_connected: dict_get_bool(dict, c"ExternalConnected"),
        fully_charged: dict_get_bool(dict, c"FullyCharged"),
        device_name: dict_get_string(dict, c"DeviceName"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn compute_watts_gates_tiny_elapsed_intervals() {
        assert_eq!(compute_watts(Some(1.0), 0.0, false), None);
        assert_eq!(compute_watts(Some(1.0), 0.001, false), None);
        assert_eq!(compute_watts(Some(1.0), 0.049, true), None);
        assert_eq!(compute_watts(Some(1.0), f64::NAN, false), None);
        assert_eq!(compute_watts(Some(0.0), 0.1, false), None);
        assert_eq!(compute_watts(Some(0.0), 0.1, true), Some(0.0));
        let cpu_w = compute_watts(Some(0.25), 0.05, false).expect("valid cpu watts");
        assert!((cpu_w - 5.0).abs() < 1e-4);
    }

    #[test]
    fn ioreport_missing_dylib_returns_none_without_panic() {
        assert!(IoReportSession::open_from_path(c"/nonexistent/libIOReport.dylib").is_none());
    }

    #[test]
    fn dvfs_alignment_preserves_interior_zeros_and_unnamed_states() {
        let mut raw = Vec::new();
        for freq_hz in [0u32, 338_000_000, 0, 796_000_000] {
            raw.extend_from_slice(&freq_hz.to_le_bytes());
            raw.extend_from_slice(&700u32.to_le_bytes());
        }
        let table = parse_voltage_states_mhz(&raw);
        assert_eq!(table, vec![Some(338), None, Some(796)]);

        // Interior 0 Hz placeholder (P2) must not shift P3 onto index 1.
        let mut weighted = 0.0;
        let mut total = 0.0;
        accumulate_state_residency(
            [
                (Some("OFF".into()), 100),
                (Some("P1".into()), 10),
                (Some("P2".into()), 50),
                (Some("P3".into()), 10),
            ],
            &table,
            &mut weighted,
            &mut total,
        );
        assert_eq!(finish_weighted_freq(weighted, total), Some(567));

        // Unnamed non-idle entry must also advance the positional index without shifting P3.
        let mut weighted_unnamed = 0.0;
        let mut total_unnamed = 0.0;
        accumulate_state_residency(
            [
                (Some("OFF".into()), 100),
                (Some("P1".into()), 10),
                (None, 25),
                (Some("P3".into()), 10),
                (Some("P4".into()), 20),
            ],
            &table,
            &mut weighted_unnamed,
            &mut total_unnamed,
        );
        assert_eq!(finish_weighted_freq(weighted_unnamed, total_unnamed), Some(567));
    }

    #[test]
    fn thermal_reader_gracefully_handles_missing_sensors() {
        if let Some(reader) = ThermalReader::open() {
            let reading = reader.read();
            if let Some(temp) = reading.cpu_celsius {
                assert!((-10.0..=150.0).contains(&temp), "unexpected cpu temp: {temp}");
            }
            if let Some(temp) = reading.gpu_celsius {
                assert!((-10.0..=150.0).contains(&temp), "unexpected gpu temp: {temp}");
            }
        }
    }

    #[test]
    fn iokit_and_ioreport_probe_real_hardware_without_panic() {
        let agx = read_agx_performance_stats();
        let disk = read_disk_io_totals();
        let battery = read_apple_smart_battery();
        assert!(agx.is_some() || disk.is_some() || battery.is_some());
        if let Some(ref b) = battery {
            assert!(
                b.current_capacity.is_some() || b.design_capacity.is_some(),
                "expected at least one capacity field on AppleSmartBattery: {b:?}"
            );
        }

        if let Some(mut session) = IoReportSession::open() {
            thread::sleep(Duration::from_millis(120));
            if let Some(r) = session.sample() {
                if let Some(w) = r.cpu_watts {
                    assert!(w.is_finite() && w > 0.0, "bad cpu watts: {w}");
                }
                if let Some(w) = r.gpu_watts {
                    assert!(w.is_finite() && w >= 0.0, "bad gpu watts: {w}");
                }
            }
        }
    }
}
