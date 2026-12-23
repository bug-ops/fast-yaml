/// Memory of one kept error beyond what it copies.
///
/// Measured on jsonschema 0.66.1 in requested heap bytes: collecting the errors of a document peaks
/// at about 390 bytes per kept error, nested ones included, and at up to 490 through a chain of 8
/// `$ref`s or under `unevaluated*`. A longer chain takes more (600 at 32, 3000 at 512), which the
/// budget covers since each `$ref` is charged as an application of its own.
/// `tests/schema_error_memory.rs`, which includes this file, fails when an error needs more.
pub const ERROR_BYTES: usize = 512;
