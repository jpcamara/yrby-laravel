//! `{{ yrby_document(body) }}`: the page's tag for a document, for MiniJinja
//! views.

use laravel::view::minijinja::value::{Kwargs, Value};
use laravel::view::minijinja::{Environment, Error, ErrorKind};

/// Adds `yrby_document` to the app's templates.
///
/// ```html
/// {{ yrby_document(body) }}
/// {{ yrby_document(body, user=user, id="editor") }}
/// ```
///
/// `body` is a document the handler passed to the view
/// (`data! { body => post.document("body") }`). `user` is who this person
/// is, for everyone else's carets. Anything else becomes an attribute of
/// the tag.
pub(crate) fn register(environment: &mut Environment<'static>) {
    environment.add_function("yrby_document", tag);
}

fn tag(document: Value, attributes: Kwargs) -> Result<Value, Error> {
    let Some(src) = document.as_str().filter(|src| src.starts_with('/')) else {
        return Err(Error::new(
            ErrorKind::InvalidOperation,
            "yrby_document takes a document the handler passed to the view, such as \
             `data! { body => post.document(\"body\") }`",
        ));
    };
    let mut html = format!("<yrby-document src=\"{}\"", escape(src));
    for name in attributes.args() {
        let value: Value = attributes.get(name)?;
        if !is_attribute(name) {
            return Err(Error::new(
                ErrorKind::InvalidOperation,
                format!("yrby_document: {name:?} can't be an attribute name"),
            ));
        }
        if value.is_none() || value.is_undefined() {
            continue;
        }
        let text = match value.as_str() {
            Some(text) => text.to_string(),
            // A map or a list, such as `user`, goes in as JSON.
            None => serde_json::to_string(&value).map_err(|error| {
                Error::new(
                    ErrorKind::InvalidOperation,
                    format!("yrby_document: {name}: {error}"),
                )
            })?,
        };
        html.push_str(&format!(" {name}=\"{}\"", escape(&text)));
    }
    html.push_str("></yrby-document>");
    Ok(Value::from_safe_string(html))
}

fn is_attribute(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            other => escaped.push(other),
        }
    }
    escaped
}
