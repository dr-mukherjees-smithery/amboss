use syn::{Path, parse_str};

fn crate_root_from_prefix(prefix: &[&str], stop_segment: &str) -> String {
    // Anything under `tests/` belongs to the local test crate, regardless of a
    // workspace prefix in the file path.
    if stop_segment == "tests" {
        return "crate".to_string();
    }

    prefix
        .last()
        .map(|s| s.to_string())
        .unwrap_or_else(|| "crate".into())
}

pub fn file_location_2_base_path(file_path: &str) -> Path {
    let mut segments = file_path.split('/');
    let mut prefix = Vec::new();
    let stop_segment;

    loop {
        match segments.next() {
            Some(segment) if segment != "src" && segment != "tests" => prefix.push(segment),
            Some(segment) => {
                stop_segment = segment;
                break;
            }
            None => panic!("file path needs to contain 'src/' or 'tests/'"),
        }
    }

    let module_parts: Vec<&str> = segments.collect();
    let root = crate_root_from_prefix(&prefix, stop_segment);

    let dirty_result = format!("{}::{}", root, module_parts.join("::"));
    let path = match &dirty_result[dirty_result.rfind("::").unwrap()..] {
        "::mod.rs" => dirty_result[..dirty_result.len() - 8].to_string(),
        file if file.ends_with(".rs") => dirty_result[..dirty_result.len() - 3].to_string(),
        file => {
            panic!(
                "File location doesn't end with a '.rs' file: '{}'",
                &file[2..]
            );
        }
    };
    parse_str(&path).expect("Could not convert the file path to a rust path")
}

#[cfg(test)]
mod tests {
    use syn::{Path, parse_quote};

    use super::file_location_2_base_path;

    #[test]
    #[should_panic(expected = "file path needs to contain 'src/'")]
    fn test_file_file_location_2_base_path_no_src() {
        file_location_2_base_path("main.rs");
    }

    #[test]
    #[should_panic(expected = "File location doesn't end with a '.rs' file: 'main'")]
    fn test_file_file_location_2_base_path_main_no_rs() {
        file_location_2_base_path("src/module/main");
    }
    #[test]
    #[should_panic(expected = "File location doesn't end with a '.rs' file: 'mod'")]
    fn test_file_file_location_2_base_path_no_rs() {
        file_location_2_base_path("src/module/mod");
    }
    #[test]
    fn test_file_file_location_2_base_path_zero_levels() {
        let expected: Path = parse_quote!(crate::main);
        assert_eq!(expected, file_location_2_base_path("src/main.rs"));
    }
    #[test]
    fn test_file_file_location_2_base_path_one_level() {
        let expected: Path = parse_quote!(crate::domain::model);
        assert_eq!(expected, file_location_2_base_path("src/domain/model.rs"));
    }
    #[test]
    fn test_file_file_location_2_base_path_two_levels() {
        let expected: Path = parse_quote!(crate::domain::model::item);
        assert_eq!(
            expected,
            file_location_2_base_path("src/domain/model/item.rs")
        );
    }
    #[test]
    fn test_file_file_location_2_base_path_multiple_levels() {
        let expected: Path = parse_quote!(crate::domain::model::items::entity);
        assert_eq!(
            expected,
            file_location_2_base_path("src/domain/model/items/entity.rs")
        );
    }
    #[test]
    fn test_file_file_location_2_base_path_one_level_with_mod() {
        let expected: Path = parse_quote!(crate::domain::model);
        assert_eq!(
            expected,
            file_location_2_base_path("src/domain/model/mod.rs")
        );
    }
    #[test]
    fn test_file_file_location_2_base_path_two_levels_with_mod() {
        let expected: Path = parse_quote!(crate::domain::model::item);
        assert_eq!(
            expected,
            file_location_2_base_path("src/domain/model/item/mod.rs")
        );
    }
    #[test]
    fn test_file_file_location_2_base_path_multiple_levels_with_mod() {
        let expected: Path = parse_quote!(crate::domain::model::items::entity);
        assert_eq!(
            expected,
            file_location_2_base_path("src/domain/model/items/entity/mod.rs")
        );
    }

    #[test]
    fn test_file_location_2_base_path_external_crate() {
        let expected: Path = parse_quote!(todo_values::items::todo_item);
        assert_eq!(
            expected,
            file_location_2_base_path("app_core/todo_values/src/items/todo_item.rs",)
        );
    }

    #[test]
    fn test_file_location_2_base_path_prefixed_src_uses_crate_name() {
        let expected: Path = parse_quote!(amboss_generator::good_source_file);
        assert_eq!(
            expected,
            file_location_2_base_path("amboss_generator/src/good_source_file/mod.rs")
        );
    }

    #[test]
    fn test_file_location_2_base_path_tests_crate_root() {
        let expected: Path = parse_quote!(crate::good_source_file);
        assert_eq!(
            expected,
            file_location_2_base_path("amboss_generator/tests/good_source_file/mod.rs")
        );
    }
}
