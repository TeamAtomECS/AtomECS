//! Derive macros of AtomECS. Use them through `atomecs`, which re-exports each next to its trait.
use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, parse_quote, Data, DeriveInput, Fields};

/// Implements `atomecs::ramp::Lerp` by interpolating each named field.
///
/// The type must implement `Clone`, and each field must support `f64 * field` and `field * f64` and `+`.
#[proc_macro_derive(Lerp)]
pub fn derive_lerp(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let name = &input.ident;
    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => named.named.iter().map(|f| f.ident.clone().unwrap()),
            _ => {
                return syn::Error::new_spanned(
                    name,
                    "Lerp can only be derived for structs with named fields",
                )
                .to_compile_error()
                .into()
            }
        },
        _ => {
            return syn::Error::new_spanned(name, "Lerp can only be derived for structs")
                .to_compile_error()
                .into()
        }
    };
    let (generics, types, bounds) = input.generics.split_for_impl();
    quote! {
        impl #generics ::atomecs::ramp::Lerp<#name #types> for #name #types #bounds {
            fn lerp(&self, other: &Self, amount: f64) -> Self {
                let mut output = self.clone();
                #(output.#fields = self.#fields * (1.0 - amount) + amount * other.#fields;)*
                output
            }
        }
    }
    .into()
}

/// Implements `atomecs::clear::Clearable` with the type's `Default`.
#[proc_macro_derive(Clearable)]
pub fn derive_clearable(input: TokenStream) -> TokenStream {
    let mut input = parse_macro_input!(input as DeriveInput);
    input
        .generics
        .make_where_clause()
        .predicates
        .push(parse_quote!(Self: ::core::default::Default));
    let name = &input.ident;
    let (generics, types, bounds) = input.generics.split_for_impl();
    quote! {
        impl #generics ::atomecs::clear::Clearable for #name #types #bounds {
            fn cleared() -> Self {
                ::core::default::Default::default()
            }
        }
    }
    .into()
}
