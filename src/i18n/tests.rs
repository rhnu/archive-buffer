use std::collections::HashMap;

use super::load;

#[test]
fn project_help_uses_the_requested_language() {
    let english = load(&["en-US".parse().unwrap()]);
    let chinese = load(&["zh-Hans-CN".parse().unwrap()]);

    for key in [
        "about",
        "input",
        "volume",
        "output",
        "trim-memory",
        "display",
    ] {
        assert!(english.has(key), "missing English help for {key}");
        assert_ne!(
            chinese.get(key),
            english.get(key),
            "expected Chinese help for {key}"
        );
    }
}

#[test]
fn runtime_messages_keep_names_and_exact_sizes_in_both_languages() {
    let path = r"D:\输入\part {2}.rar";
    for (locale, password_word, memory_word) in
        [("en-US", "Password", "memory"), ("zh-CN", "密码", "内存")]
    {
        let messages = load(&[locale.parse().unwrap()]);
        let prompt = messages.get_args(
            "password-prompt",
            HashMap::from([("name", path), ("layer", "17")]),
        );
        assert!(prompt.contains(password_word) && prompt.contains(path) && prompt.contains("17"));

        let sizes = HashMap::from([
            ("limit", "9007199254740993"),
            ("committed", "731"),
            ("available", "419"),
        ]);
        let error = messages.get_args("memory-exhausted", sizes.clone());
        assert!(error.contains(memory_word));
        for size in sizes.values() {
            assert!(error.contains(size));
        }
    }
}

#[test]
fn volume_and_output_errors_identify_the_file_in_both_languages() {
    let missing = "summer.part02.rar";
    let path = r"D:\输出\holiday {1}.jpg";
    for (locale, missing_word, create_word) in
        [("en-US", "missing", "Creating"), ("zh-CN", "缺少", "新建")]
    {
        let messages = load(&[locale.parse().unwrap()]);
        let volume = messages.get_args(
            "volume-set-missing-member",
            HashMap::from([("name", missing)]),
        );
        let create = messages.get_args("output-create-file", HashMap::from([("path", path)]));
        assert!(volume.contains(missing_word) && volume.contains(missing));
        assert!(create.contains(create_word) && create.contains(path));
    }
}
