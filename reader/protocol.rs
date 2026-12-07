// Pipe frames use little-endian u64 fields. Keep the status codes stable so
// both the embedded reader and a reader installed beside the application work.
pub const DATA: u64 = 0;
pub const MISSING: u64 = 1;
pub const CHANGED: u64 = 2;
pub const TOO_LARGE: u64 = 3;
pub const INVALID: u64 = 4;
pub const NATIVE_ERROR: u64 = 5;
