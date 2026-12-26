#![no_main]
// Every parser of untrusted input (EXIF, .trashinfo, .desktop, mimeapps.list, tar/zip/7z
// listings, lsblk/gio output, settings, search queries, file names…), chosen by the first byte.
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    fm_core::fuzzing::exercise(data);
});
