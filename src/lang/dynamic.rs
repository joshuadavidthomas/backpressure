use std::sync::Arc;

use camino::Utf8Path;
use libloading::Library;
use tree_sitter::Language;
use tree_sitter_language::LanguageFn;

use crate::error::Error;

type RawLanguageFn = unsafe extern "C" fn() -> *const ();

/// Dynamically load a Tree-sitter grammar shared library (`.dylib`, `.so`, `.dll`).
///
/// Validates that the grammar's ABI version falls within `tree-sitter`'s supported range.
/// Returns both the [`Language`] and an `Arc<Library>` that the caller MUST keep alive
/// for at least as long as the `Language` or any `Query` built from it is in use.
pub fn load_grammar(
    language_name: &str,
    library_path: &Utf8Path,
    symbol_name: &str,
) -> Result<(Language, Arc<Library>), Error> {
    // SAFETY: Loading a native shared library executes its platform initializers; the path
    // comes explicitly from an installed language pack or user `.bp.toml` config file.
    let library =
        unsafe { Library::new(library_path.as_std_path()) }.map_err(|err| Error::LoadLibrary {
            language: language_name.to_owned(),
            path: library_path.to_owned(),
            source: err,
        })?;

    let symbol_bytes = format!("{symbol_name}\0");
    // SAFETY: Standard Tree-sitter grammars export `const TSLanguage *tree_sitter_<name>(void)`,
    // which matches `RawLanguageFn`. The returned function pointer stays valid while `library`
    // remains loaded via the `Arc<Library>` returned alongside `Language`.
    let raw_fn: RawLanguageFn = unsafe {
        let sym = library
            .get::<RawLanguageFn>(symbol_bytes.as_bytes())
            .map_err(|err| Error::LoadSymbol {
                language: language_name.to_owned(),
                symbol: symbol_name.to_owned(),
                path: library_path.to_owned(),
                source: err,
            })?;
        *sym
    };

    // SAFETY: `raw_fn` was resolved from a Tree-sitter grammar symbol with the standard C ABI.
    let lang_fn = unsafe { LanguageFn::from_raw(raw_fn) };
    let language = Language::from(lang_fn);

    let abi = language.abi_version();
    if !(tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION)
        .contains(&abi)
    {
        return Err(Error::UnsupportedAbi {
            language: language_name.to_owned(),
            path: library_path.to_owned(),
            found: abi,
            min: tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION,
            max: tree_sitter::LANGUAGE_VERSION,
        });
    }

    Ok((language, Arc::new(library)))
}
