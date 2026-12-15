//! The `#[per_atom]` macro of AtomECS. Use it through `atomecs::per_atom`, which explains how.
use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::{format_ident, quote};
use syn::{
    parse::Parser, parse_macro_input, parse_quote, spanned::Spanned, Error, FnArg, GenericArgument,
    GenericParam, Ident, ItemFn, Pat, PathArguments, Result, Type,
};

/// Turns a function of one atom into a system that runs it for every atom. See `atomecs::per_atom`.
#[proc_macro_attribute]
pub fn per_atom(args: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as ItemFn);
    system(args.into(), item)
        .unwrap_or_else(|e| e.to_compile_error())
        .into()
}

/// What an argument of the function belongs to.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Atom,
    Other,
    Linked,
    Resource,
    Random,
}

struct Arg {
    role: Role,
    name: Ident,
    /// The type behind the reference, `Res` or `Option`.
    ty: Type,
    write: bool,
    optional: bool,
}

/// If `ty` is `Name<T>`, returns `T`.
fn inside<'a>(ty: &'a Type, name: &str) -> Option<&'a Type> {
    let Type::Path(path) = ty else { return None };
    let last = path.path.segments.last()?;
    match &last.arguments {
        PathArguments::AngleBracketed(g) if last.ident == name => match g.args.first()? {
            GenericArgument::Type(t) => Some(t),
            _ => None,
        },
        _ => None,
    }
}

/// Reads one argument, and changes it to what the function over one atom takes.
fn argument(arg: &mut FnArg) -> Result<Arg> {
    let FnArg::Typed(arg) = arg else {
        return Err(Error::new(arg.span(), "`self` is not allowed"));
    };
    let Pat::Ident(pat) = &*arg.pat else {
        return Err(Error::new(arg.pat.span(), "expected a name"));
    };
    let name = pat.ident.clone();

    let mut role = Role::Atom;
    for attr in &arg.attrs {
        role = match attr.path().get_ident().map(|i| i.to_string()).as_deref() {
            Some("other") if role == Role::Atom => Role::Other,
            Some("linked") if role == Role::Atom => Role::Linked,
            _ => {
                return Err(Error::new(
                    attr.span(),
                    "expected either `#[other]` or `#[linked]`",
                ))
            }
        }
    }
    arg.attrs.clear();

    if let Some(ty) = inside(&arg.ty, "Res").cloned() {
        if role != Role::Atom {
            return Err(Error::new(
                arg.ty.span(),
                "a resource belongs to neither the atom nor the other entity",
            ));
        }
        *arg.ty = parse_quote!(&#ty);
        return Ok(Arg {
            role: Role::Resource,
            name,
            ty,
            write: false,
            optional: false,
        });
    }

    let optional = inside(&arg.ty, "Option");
    if optional.is_some() && role != Role::Other {
        return Err(Error::new(
            arg.ty.span(),
            "only `#[other]` arguments can be optional. Use `filter` to choose atoms",
        ));
    }
    let Type::Reference(reference) = optional.unwrap_or(&arg.ty) else {
        return Err(Error::new(
            arg.ty.span(),
            "expected `&Component`, `&mut Component`, `Res<Resource>` or `&mut Random`",
        ));
    };
    let (ty, write) = ((*reference.elem).clone(), reference.mutability.is_some());
    if matches!(&ty, Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Random")) {
        if role != Role::Atom || !write {
            return Err(Error::new(
                arg.ty.span(),
                "expected `&mut Random`, without attributes",
            ));
        }
        role = Role::Random;
    }
    if role == Role::Other && write {
        return Err(Error::new(
            arg.ty.span(),
            "every atom would write to the same `#[other]` entity at once. \
             Write to the atom, or to a `#[linked]` value",
        ));
    }
    Ok(Arg {
        role,
        name,
        ty,
        write,
        optional: optional.is_some(),
    })
}

fn system(attributes: Tokens, mut item: ItemFn) -> Result<Tokens> {
    let (mut filter, mut other_filter): (Type, Type) = (parse_quote!(()), parse_quote!(()));
    let mut filters_others = None;
    syn::meta::parser(|meta| {
        if meta.path.is_ident("filter") {
            filter = meta.value()?.parse()?;
        } else if meta.path.is_ident("other_filter") {
            filters_others = Some(meta.path.span());
            other_filter = meta.value()?.parse()?;
        } else {
            return Err(meta.error("expected `filter = ...` or `other_filter = ...`"));
        }
        Ok(())
    })
    .parse2(attributes)?;

    let args = item
        .sig
        .inputs
        .iter_mut()
        .map(argument)
        .collect::<Result<Vec<_>>>()?;
    let with = |role: Role| args.iter().filter(move |a| a.role == role);
    let linked = with(Role::Linked).next();
    let looped = linked.is_some() || with(Role::Other).next().is_some();
    let random = with(Role::Random).next().is_some();
    if let (false, Some(span)) = (looped, filters_others) {
        return Err(Error::new(
            span,
            "this function has no `#[other]` or `#[linked]` arguments",
        ));
    }

    // Everything the generated system refers to
    let lib = quote!(::atomecs::per_atom::__macro);
    // Names that cannot clash with those of the function's arguments
    let hidden = |name: &str| Ident::new(&format!("__{name}"), Span::mixed_site());
    let [atoms, others, batches, source, number, index, stream] = [
        "atoms", "others", "batches", "source", "number", "index", "stream",
    ]
    .map(hidden);

    // The function over one atom goes inside the system, under another name.
    let name = item.sig.ident.clone();
    let vis = std::mem::replace(&mut item.vis, syn::Visibility::Inherited);
    let attrs = std::mem::take(&mut item.attrs);
    let physics = format_ident!("__{name}");
    item.sig.ident = physics.clone();

    let generics = item.sig.generics.clone();
    let params = &generics.params;
    let predicates = generics.where_clause.iter().flat_map(|w| &w.predicates);
    let types: Vec<_> = generics.type_params().map(|t| &t.ident).collect();
    let generic_args: Vec<_> = params
        .iter()
        .filter_map(|p| match p {
            GenericParam::Type(t) => Some(&t.ident),
            GenericParam::Const(c) => Some(&c.ident),
            GenericParam::Lifetime(_) => None,
        })
        .collect();
    let n = linked.map(|_| quote!(const N: usize,));

    // ---- Parameters of the system ----
    let mut items = vec![];
    let mut names = vec![];
    if random {
        items.push(quote!(&'static #lib::AtomNumber));
        names.push(quote!(#number));
    }
    for a in args
        .iter()
        .filter(|a| matches!(a.role, Role::Atom | Role::Linked))
    {
        let (name, ty, mutable) = (&a.name, &a.ty, a.write.then(|| quote!(mut)));
        let ty = match a.role {
            Role::Linked => quote!(#lib::Linked<#ty, N>),
            _ => quote!(#ty),
        };
        items.push(quote!(&'static #mutable #ty));
        names.push(quote!(#mutable #name));
    }
    let mut other_items = vec![];
    let mut other_names = vec![];
    if let Some(a) = linked {
        let ty = &a.ty;
        other_items.push(quote!(&'static <#ty as #lib::PerOther>::Index));
        other_names.push(quote!(#index));
    }
    for a in with(Role::Other) {
        let (name, ty) = (&a.name, &a.ty);
        other_items.push(match a.optional {
            true => quote!(::core::option::Option<&'static #ty>),
            false => quote!(&'static #ty),
        });
        other_names.push(quote!(#name));
    }
    let others_param = looped.then(|| {
        quote! {
            #others: #lib::Query<(#(#other_items,)*), (#lib::Without<#lib::Atom>, #other_filter)>,
        }
    });
    let source_param = random.then(|| quote!(#source: #lib::RandomSource,));
    let resources = with(Role::Resource).map(|a| {
        let (name, ty) = (&a.name, &a.ty);
        quote!(#name: #lib::Res<#ty>,)
    });

    // ---- Body ----
    let call = args.iter().map(|a| {
        let name = &a.name;
        match (a.role, a.write) {
            (Role::Atom, true) => quote!(&mut *#name),
            (Role::Atom | Role::Other, _) => quote!(#name),
            (Role::Resource, _) => quote!(&*#name),
            (Role::Linked, true) => quote!(&mut #name.contents[#index]),
            (Role::Linked, false) => quote!(&#name.contents[#index]),
            // Every laser needs its own random numbers.
            (Role::Random, _) if linked.is_some() => {
                quote!(&mut #source.get(#stream, #number, #index as u32 + 1))
            }
            (Role::Random, _) => quote!(&mut #source.get(#stream, #number, 0)),
        }
    });
    if random && looped && linked.is_none() {
        return Err(Error::new(
            with(Role::Random).next().unwrap().name.span(),
            "random numbers need a `#[linked]` argument here, to differ between `#[other]` entities",
        ));
    }
    let call = quote!(#physics::<#(#generic_args),*>(#(#call),*););
    let gather = looped.then(|| {
        let item = match linked {
            Some(_) => {
                let names = &other_names[1..];
                quote!((#lib::index_below::<_, N>(#index), #(#names,)*))
            }
            None => quote!((#(#other_names,)*)),
        };
        // Going through the query for every atom would be slow.
        quote! {
            let #others: ::std::vec::Vec<_> = #others.iter().map(|(#(#other_names,)*)| #item).collect();
            if #others.is_empty() {
                return;
            }
        }
    });
    let call = match looped {
        true => {
            let other_args = with(Role::Other).map(|a| &a.name);
            let first = linked.map(|_| quote!(#index,));
            quote!(for &(#first #(#other_args,)*) in &#others { #call })
        }
        false => call,
    };
    let stream_of = random.then(|| {
        let name = name.to_string();
        quote! {
            let #stream = #lib::stream(
                concat!(module_path!(), "::", #name),
                &[#(::core::any::type_name::<#types>()),*],
            );
        }
    });
    // Mark each component as changed once, rather than for every laser.
    let writes = args
        .iter()
        .filter(|a| a.write && matches!(a.role, Role::Atom | Role::Linked))
        .map(|a| &a.name);

    Ok(quote! {
        #(#attrs)*
        #[allow(clippy::too_many_arguments, clippy::type_complexity)]
        #vis fn #name<#n #params>(
            mut #atoms: #lib::Query<(#(#items,)*), (#lib::With<#lib::Atom>, #filter)>,
            #others_param
            #(#resources)*
            #source_param
            #batches: #lib::Res<#lib::AtomECSBatchStrategy>,
        )
        where
            // `Added` and `Changed` are not allowed.
            #filter: #lib::ArchetypeFilter,
            #other_filter: #lib::ArchetypeFilter,
            #(#predicates,)*
        {
            #[inline]
            #[allow(clippy::too_many_arguments)]
            #item

            #gather
            #stream_of
            #atoms
                .par_iter_mut()
                .batching_strategy(#batches.0.clone())
                .for_each(|(#(#names,)*)| {
                    #(let #writes = &mut *#writes;)*
                    #call
                });
        }
    })
}
