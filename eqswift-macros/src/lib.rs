use proc_macro::TokenStream;
use quote::quote;

/// Export a function, method, impl block, or trait to foreign languages.
///
/// Thin wrapper around `#[uniffi::export]`:
///
/// ```ignore
/// #[eqswift::export]
/// fn hello(name: String) -> String {
///     format!("Hello, {name}!")
/// }
/// ```
///
/// For constructors inside exported impl blocks, use `#[uniffi::constructor]`:
///
/// ```ignore
/// #[derive(eqswift::Object)]
/// pub struct Greeter;
///
/// #[eqswift::export]
/// impl Greeter {
///     #[uniffi::constructor]
///     pub fn new() -> Self { Self }
///
///     pub fn greet(&self, name: String) -> String {
///         format!("Hello, {name}!")
///     }
/// }
/// ```
#[proc_macro_attribute]
pub fn export(args: TokenStream, input: TokenStream) -> TokenStream {
    let args = proc_macro2::TokenStream::from(args);
    let input = proc_macro2::TokenStream::from(input);

    quote! {
        #[::eqswift::__uniffi_export(#args)]
        #input
    }
    .into()
}

/// One-time setup macro.
///
/// Expands to `uniffi::setup_scaffolding!()`. Call **once** at the top of your
/// crate root (`lib.rs`) before any exported items. If the current target has no
/// direct `uniffi` dependency, this also supplies UniFFI's `::uniffi` paths.
///
/// ```ignore
/// eqswift::setup!();
///
/// #[eqswift::export]
/// pub fn add(a: u32, b: u32) -> u32 { a + b }
/// ```
#[proc_macro]
pub fn setup(_input: TokenStream) -> TokenStream {
    // Keep imports private instead of adding the whole UniFFI API to eqswift.
    // `::uniffi::deps::trace!` needs `deps` resolved before glob expansion finishes.
    let alias = (!has_uniffi()).then(|| {
        quote! {
            extern crate self as uniffi;
            use ::eqswift::__uniffi::{deps, *};
        }
    });
    quote! {
        #alias
        ::eqswift::setup_scaffolding!();
    }
    .into()
}

// A macro-expanded `extern crate` cannot shadow a real --extern. Cargo has already
// resolved renames, optional features, target triples, cfgs and dev-dependencies for
// this compilation; checking the manifest instead would have to reproduce that work.
fn has_uniffi() -> bool {
    let mut after_extern = false;
    std::env::args_os().any(|arg| {
        let arg = arg.as_encoded_bytes();
        let spec = if after_extern {
            Some(arg)
        } else {
            arg.strip_prefix(b"--extern=")
        };
        after_extern = arg == b"--extern";
        spec.is_some_and(|s| s == b"uniffi" || s.starts_with(b"uniffi="))
    })
}
