use proc_macro::{Span, TokenStream};
use quote::quote;
use syn::{Data, DeriveInput, Field, Index, Member, parse_macro_input};

const NESTED_WORLD: &str = "NestedWorld";
const WORLD_ATTR: &str = "world";

pub fn derive_nested_world(input: TokenStream) -> TokenStream {
    let ast = parse_macro_input!(input as DeriveInput);
    let bevy_ecs_path = crate::bevy_ecs_path();

    let ident = &ast.ident;
    let field_member = match get_world_field(&ast) {
        Ok(member) => member,
        Err(err) => {
            return err.into_compile_error().into();
        }
    };
    let (impl_generics, ty_generics, where_clause) = ast.generics.split_for_impl();

    TokenStream::from(quote! {
        impl #impl_generics #bevy_ecs_path::world::NestedWorld for #ident #ty_generics #where_clause {
            fn world(&self) -> &#bevy_ecs_path::world::World {
                &self.#field_member
            }

            fn world_mut(&mut self) -> &mut #bevy_ecs_path::world::World {
                &mut self.#field_member
            }
        }
    })
}

fn get_world_field(ast: &DeriveInput) -> syn::Result<Member> {
    let world_attr_str = format!("`#[{WORLD_ATTR}]`");

    match &ast.data {
        Data::Struct(data_struct) if data_struct.fields.is_empty() => Err(syn::Error::new(
            Span::call_site().into(),
            format!("{NESTED_WORLD} cannot be derived on field-less structs"),
        )),
        Data::Struct(data_struct) if data_struct.fields.len() == 1 => {
            let field = data_struct.fields.iter().next().unwrap();
            let member = to_member(field, 0);
            Ok(member)
        }
        Data::Struct(data_struct) => {
            let mut selected_field: Option<Member> = None;
            for (index, field) in data_struct.fields.iter().enumerate() {
                for attr in &field.attrs {
                    if !attr.meta.path().is_ident(WORLD_ATTR) {
                        continue;
                    }

                    attr.meta.require_path_only()?;

                    if selected_field.is_some() {
                        return Err(syn::Error::new_spanned(
                            attr,
                            format!(
                                "{world_attr_str} attribute can only be used on a single field"
                            ),
                        ));
                    }

                    let member = to_member(field, index);
                    selected_field = Some(member);
                }
            }

            if let Some(selected_field) = selected_field {
                Ok(selected_field)
            } else {
                Err(syn::Error::new(
                    Span::call_site().into(),
                    format!("deriving {NESTED_WORLD} on multi-field structs requires one field to have the {world_attr_str} attribute"),
                ))
            }
        }
        _ => Err(syn::Error::new(
            Span::call_site().into(),
            format!("{NESTED_WORLD} can only be derived on structs"),
        )),
    }
}

fn to_member(field: &Field, index: usize) -> Member {
    field
        .ident
        .as_ref()
        .map(|name| Member::Named(name.clone()))
        .unwrap_or_else(|| Member::Unnamed(Index::from(index)))
}