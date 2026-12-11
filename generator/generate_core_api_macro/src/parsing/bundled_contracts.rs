use parse_rust_file_macro::parsing::parse_source::parse_source;
use parse_rust_file_macro::parsing::read_rust_files::{
    ParsedFile, SourceCodeString, read_rust_file_content,
};
use proc_macro2::Span;
use quote::ToTokens;
use syn::{Item, Result};

/// The module paths of every contract Amboss carries.
#[cfg(test)]
pub(crate) fn bundled_contract_paths() -> Vec<&'static str> {
    BUNDLED_CONTRACTS.iter().map(|(path, _)| *path).collect()
}

/// Amboss's contract modules by the module path an app names them with,
/// each with its source. An app depends on Amboss through git or crates.io,
/// so there is no file of its own to point `effects:` at; the generator
/// carries the source instead.
const BUNDLED_CONTRACTS: &[(&str, &str)] = &[
    (
        "amboss_capabilities::clock",
        include_str!("../../../../capabilities/clock/src/contract.rs"),
    ),
    (
        "amboss_capabilities::crypto",
        include_str!("../../../../capabilities/crypto/src/contract.rs"),
    ),
    (
        "amboss_capabilities::device_info",
        include_str!("../../../../capabilities/device_info/src/contract.rs"),
    ),
    (
        "amboss_capabilities::download_staging",
        include_str!("../../../../capabilities/download_staging/src/contract.rs"),
    ),
    (
        "amboss_capabilities::persistence",
        include_str!("../../../../capabilities/persistence/src/contract.rs"),
    ),
    (
        "amboss_capabilities::private_files",
        include_str!("../../../../capabilities/private_files/src/contract.rs"),
    ),
    (
        "amboss_capabilities::random",
        include_str!("../../../../capabilities/random/src/contract.rs"),
    ),
    (
        "amboss_capabilities::secret_store",
        include_str!("../../../../capabilities/secret_store/src/contract.rs"),
    ),
    (
        "amboss_capabilities::secure_hardware",
        include_str!("../../../../capabilities/secure_hardware/src/contract.rs"),
    ),
    (
        "amboss_capabilities::media_library",
        include_str!("../../../../capabilities/media_library/src/contract.rs"),
    ),
    (
        "amboss_capabilities::hotspot",
        include_str!("../../../../capabilities/hotspot/src/contract.rs"),
    ),
    (
        "amboss_capabilities::wifi_aware",
        include_str!("../../../../capabilities/wifi_aware/src/contract.rs"),
    ),
    (
        "amboss_capabilities::apple_peer_wifi",
        include_str!("../../../../capabilities/apple_peer_wifi/src/contract.rs"),
    ),
    (
        "amboss_capabilities::wire",
        include_str!("../../../../capabilities/wire/src/contract.rs"),
    ),
    (
        "amboss_capabilities::nearby",
        include_str!("../../../../capabilities/nearby/src/contract.rs"),
    ),
    (
        "amboss_capabilities::text_recognition",
        include_str!("../../../../capabilities/text_recognition/src/contract.rs"),
    ),
    (
        "amboss_capabilities::document_folder",
        include_str!("../../../../capabilities/document_folder/src/contract.rs"),
    ),
    (
        "amboss_capabilities::text_measure",
        include_str!("../../../../capabilities/text_measure/src/contract.rs"),
    ),
    (
        "amboss_capabilities::store",
        include_str!("../../../../capabilities/store/src/contract.rs"),
    ),
    (
        "amboss_capabilities::pdf",
        include_str!("../../../../capabilities/pdf/src/contract.rs"),
    ),
    (
        "amboss_capabilities::background_wake",
        include_str!("../../../../capabilities/background_wake/src/contract.rs"),
    ),
];

/// An entry is a file of the app (`capabilities/…/x_effects.rs`) or,
/// without a `/`, the module path of an Amboss contract
/// (`amboss_capabilities::persistence`) — for `generate_core_api`'s `effects:`
/// and `referenced_types:`, and `generate_frb_api`'s `types:` – or one trait
/// of a contract (`amboss_capabilities::media_library::MediaLibraryEffects`):
/// the contract with its other traits left out, so an app implements only
/// the capability it uses. All come back in the order given.
pub fn read_effect_files(entries: Vec<String>) -> Result<Vec<ParsedFile>> {
    entries
        .into_iter()
        .map(|entry| {
            if entry.contains('/') {
                read_rust_file_content(vec![entry])
            } else {
                bundled_contract(&entry).map(|parsed| vec![parsed])
            }
        })
        .collect::<Result<Vec<Vec<ParsedFile>>>>()
        .map(|files| files.into_iter().flatten().collect())
}

/// Whether `module_path` (`amboss_capabilities::persistence`, spaces allowed)
/// names a contract the generator carries.
pub fn is_bundled(module_path: &str) -> bool {
    let module_path: String = module_path.split_whitespace().collect();
    BUNDLED_CONTRACTS
        .iter()
        .any(|(path, _)| *path == module_path)
}

fn bundled_contract(module_path: &str) -> Result<ParsedFile> {
    if let Some((module, trait_name)) = module_path.rsplit_once("::")
        && let Some(source) = bundled_source(module)
    {
        return one_trait(module, trait_name, source);
    }
    let source = bundled_source(module_path).ok_or_else(|| {
        let known: Vec<&str> = BUNDLED_CONTRACTS.iter().map(|(path, _)| *path).collect();
        syn::Error::new(
            Span::call_site(),
            format!(
                "`{module_path}` is neither a file path nor an Amboss contract; \
                     the Amboss contracts are: {}",
                known.join(", ")
            ),
        )
    })?;
    Ok(ParsedFile {
        base_path: syn::parse_str(module_path)?,
        source_code: SourceCodeString(source.to_string()),
    })
}

/// The source of the Amboss contract at `module_path`.
fn bundled_source(module_path: &str) -> Option<&'static str> {
    BUNDLED_CONTRACTS
        .iter()
        .find(|(path, _)| *path == module_path)
        .map(|(_, source)| *source)
}

/// The contract `module` with `trait_name` its only trait: its types stay,
/// its other traits are left out.
fn one_trait(module: &str, trait_name: &str, source: &str) -> Result<ParsedFile> {
    let mut file = parse_source(source)?;
    let traits: Vec<String> = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Trait(item) => Some(item.ident.to_string()),
            _ => None,
        })
        .collect();
    if !traits.iter().any(|name| name == trait_name) {
        return Err(syn::Error::new(
            Span::call_site(),
            format!(
                "`{trait_name}` is no trait of the Amboss contract `{module}`; its traits are: {}",
                traits.join(", ")
            ),
        ));
    }
    file.items
        .retain(|item| !matches!(item, Item::Trait(item) if item.ident != trait_name));
    Ok(ParsedFile {
        base_path: syn::parse_str(module)?,
        source_code: SourceCodeString(file.to_token_stream().to_string()),
    })
}

#[cfg(test)]
mod tests {
    use quote::ToTokens;

    use super::read_effect_files;

    // Scenario: an app names the persistence contract by its module path.
    // The generator finds it without a file of the app, and imports it
    // from `amboss_capabilities`.
    #[test]
    fn an_amboss_contract_is_found_by_its_module_path() {
        let files = read_effect_files(vec!["amboss_capabilities::persistence".to_string()])
            .expect("the persistence contract is bundled");
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].base_path.to_token_stream().to_string(),
            "amboss_capabilities :: persistence"
        );
        assert!(
            files[0]
                .source_code
                .0
                .contains("pub trait PersistenceEffects")
        );
    }

    // Scenario: every Amboss contract is bundled, each with its trait.
    #[test]
    fn every_contract_is_bundled() {
        for (module, contract_trait) in [
            ("amboss_capabilities::clock", "pub trait ClockEffects"),
            ("amboss_capabilities::crypto", "pub trait CryptoEffects"),
            (
                "amboss_capabilities::device_info",
                "pub trait DeviceInfoEffects",
            ),
            (
                "amboss_capabilities::download_staging",
                "pub trait DownloadStagingEffects",
            ),
            (
                "amboss_capabilities::persistence",
                "pub trait PersistenceEffects",
            ),
            (
                "amboss_capabilities::private_files",
                "pub trait PrivateFilesEffects",
            ),
            ("amboss_capabilities::random", "pub trait RandomEffects"),
            ("amboss_capabilities::secret_store", "pub trait SecretStore"),
            (
                "amboss_capabilities::media_library",
                "pub trait MediaLibraryEffects",
            ),
            ("amboss_capabilities::hotspot", "pub trait HotspotEffects"),
            (
                "amboss_capabilities::wifi_aware",
                "pub trait WifiAwareEffects",
            ),
            (
                "amboss_capabilities::apple_peer_wifi",
                "pub trait ApplePeerWifiEffects",
            ),
            (
                "amboss_capabilities::secure_hardware",
                "pub trait SecureHardware",
            ),
            (
                "amboss_capabilities::text_recognition",
                "pub trait TextRecognitionEffects",
            ),
            (
                "amboss_capabilities::document_folder",
                "pub trait DocumentFolderEffects",
            ),
            (
                "amboss_capabilities::text_measure",
                "pub trait TextMeasureEffects",
            ),
            ("amboss_capabilities::store", "pub trait StoreEffects"),
            (
                "amboss_capabilities::background_wake",
                "pub trait BackgroundWakeEffects",
            ),
        ] {
            let files = read_effect_files(vec![module.to_string()]).expect("bundled");
            assert!(files[0].source_code.0.contains(contract_trait), "{module}");
        }
    }

    // Scenario: a module path that is no Amboss contract is refused, naming
    // the ones there are.
    #[test]
    fn an_unknown_module_path_names_the_known_contracts() {
        let error = read_effect_files(vec!["amboss_capabilities::teleport".to_string()])
            .err()
            .expect("an unknown contract is an error");
        let message = error.to_string();
        assert!(
            message.contains("`amboss_capabilities::teleport`"),
            "{message}"
        );
        assert!(
            message.contains("amboss_capabilities::persistence"),
            "{message}"
        );
    }

    // Scenario: an app names one trait of a contract – the media library's
    // effects, not its prompts –: the contract comes back under its module
    // path, its types kept and the other trait left out, so only the named
    // one is parsed as a capability. A name that is no trait of the
    // contract is refused, naming its traits.
    #[test]
    fn one_trait_of_a_contract_is_named_by_its_path() {
        let files = read_effect_files(vec![
            "amboss_capabilities::media_library::MediaLibraryEffects".to_string(),
        ])
        .expect("the trait is the contract's");
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].base_path.to_token_stream().to_string(),
            "amboss_capabilities :: media_library"
        );
        let effects = crate::parsing::parse_effects::parse_effects(&files).expect("parsed");
        let traits: Vec<String> = effects
            .iter()
            .map(|effect| effect.trait_ident.to_string())
            .collect();
        assert_eq!(traits, ["MediaLibraryEffects"]);
        assert!(files[0].source_code.0.contains("MediaChanges"));

        let error = read_effect_files(vec![
            "amboss_capabilities::media_library::GalleryEffects".to_string(),
        ])
        .err()
        .expect("no trait of the contract");
        let message = error.to_string();
        assert!(
            message.contains("`GalleryEffects` is no trait"),
            "{message}"
        );
        assert!(
            message.contains("MediaLibraryEffects, MediaLibraryPrompts"),
            "{message}"
        );
    }

    // Scenario: a module path is a bundled contract only when the table
    // has its row; spelled with the spaces a token stream prints, too.
    #[test]
    fn a_bundled_contract_is_told_by_its_row() {
        assert!(super::is_bundled("amboss_capabilities::persistence"));
        assert!(super::is_bundled("amboss_capabilities :: persistence"));
        assert!(!super::is_bundled("amboss_capabilities::teleport"));
        assert!(!super::is_bundled("my_app::persistence"));
    }

    // Scenario: files and module paths mix; the order stays as given.
    #[test]
    fn files_and_contracts_mix_in_order() {
        let files = read_effect_files(vec![
            "../tests/effect_crypto_file/mod.rs".to_string(),
            "amboss_capabilities::persistence".to_string(),
        ])
        .expect("both resolve");
        let paths: Vec<String> = files
            .iter()
            .map(|file| file.base_path.to_token_stream().to_string())
            .collect();
        assert_eq!(paths[1], "amboss_capabilities :: persistence");
        assert_eq!(paths.len(), 2);
    }
}
