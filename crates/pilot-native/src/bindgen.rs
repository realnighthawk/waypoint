//! Writes the Swift side of `lib.rs`'s interface: `cargo run -p pilot-native --bin uniffi-bindgen-swift`.

fn main() {
    uniffi::uniffi_bindgen_swift()
}
