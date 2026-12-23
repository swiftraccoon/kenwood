use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const FILE: &str = "\
# before
first = 1
; also a comment
no entry

[One]
name = a b\x20
 name=c

[Two]
name=d
";

#[test]
fn a_file_keeps_every_line() -> TestResult {
    for text in ["", "\n", "a=1", "a=1\r\n\r\nb=2\r\n", FILE] {
        assert_eq!(ConfigFile::from(text).to_string(), text, "file {text:?}");
    }
    let mut file = ConfigFile::from(FILE);
    file.set(&Key::text("One", "other"), "x")?;
    assert_eq!(
        file.to_string(),
        FILE.replace(" name=c\n", " name=c\nother=x\n"),
        "file with one more line"
    );
    Ok(())
}

#[test]
fn a_value_is_that_of_the_last_entry_in_its_section() -> TestResult {
    let file = ConfigFile::from(FILE);
    for (key, value) in [
        (Key::text("", "first"), Some("1")),
        (Key::text("One", "name"), Some("c")),
        (Key::text("Two", "name"), Some("d")),
        (Key::text("", "name"), None),
        (Key::text("One", "first"), None),
        (Key::text("Three", "name"), None),
        (Key::text("", "# before"), None),
        (Key::text("", "no entry"), None),
    ] {
        assert_eq!(file.get(&key)?.as_deref(), value, "{key:?}");
    }
    let file = ConfigFile::from("call= W1AW    \r\n[A]\nx=1\n[B]\n[A]\ny=2\n");
    let call = file.get(&Key::text("", "call"))?;
    assert_eq!(call.as_deref(), Some("W1AW    "), "white space at the end");
    let (x, y) = (Key::number("A", "x"), Key::number("A", "y"));
    assert_eq!(
        (file.get(&x)?, file.get(&y)?),
        (Some(1), Some(2)),
        "two parts of one section"
    );
    Ok(())
}

#[test]
fn a_change_reaches_every_entry_with_the_name() -> TestResult {
    let name = Key::text("One", "name");
    let mut file = ConfigFile::from(FILE);
    file.set(&name, "e")?;
    let expected = FILE
        .replace("name = a b\x20\n", "name=e\n")
        .replace(" name=c\n", "name=e\n");
    assert_eq!(file.to_string(), expected, "changed file");
    assert!(file.remove(&name), "entries to remove");
    assert!(!file.remove(&name), "no entry left");
    assert_eq!(
        file.to_string(),
        expected.replace("name=e\n", ""),
        "file without the entries"
    );
    Ok(())
}

#[test]
fn a_new_entry_goes_to_the_end_of_its_section() -> TestResult {
    for (text, section, expected) in [
        ("", "", "new=1\n"),
        ("a=1", "", "a=1\nnew=1\n"),
        ("a=1\n\n[S]\nb=1\n", "", "a=1\nnew=1\n\n[S]\nb=1\n"),
        ("[S]\nb=1\n", "", "new=1\n[S]\nb=1\n"),
        ("[S]\nb=1\n\n[T]\n", "S", "[S]\nb=1\nnew=1\n\n[T]\n"),
        ("[S]\nb=1\n\n[T]", "T", "[S]\nb=1\n\n[T]\nnew=1\n"),
        ("a=1", "S", "a=1\n[S]\nnew=1\n"),
    ] {
        let new = Key::flag(section, "new");
        let mut file = ConfigFile::from(text);
        file.set(&new, &true)?;
        assert_eq!(file.to_string(), expected, "[{section}] in {text:?}");
        assert_eq!(file.get(&new)?, Some(true), "value in {text:?}");
    }
    Ok(())
}

#[test]
fn a_value_is_one_line() -> TestResult {
    let name = Key::text("One", "name");
    let mut file = ConfigFile::from(FILE);
    for value in ["a\n[Two]", "a\r", "\n"] {
        assert_eq!(
            file.set(&name, value),
            Err(Error::InvalidSecret {
                field: "name",
                expected: "a text of one line"
            }),
            "{value:?}"
        );
    }
    assert_eq!(file.to_string(), FILE, "file after refused values");
    file.set(&name, "[Two]")?;
    let value = file.get(&name)?;
    assert_eq!(value.as_deref(), Some("[Two]"), "text of one line");
    Ok(())
}

#[test]
fn a_key_has_the_type_of_its_value() -> TestResult {
    let file = ConfigFile::from("on=true\noff=0 \nnumber=7 \n");
    let flag = |name| file.get(&Key::flag("", name));
    assert_eq!(flag("on")?, Some(true), "true");
    assert_eq!(flag("off")?, Some(false), "0");
    assert_eq!(flag("none")?, None, "no entry");
    assert!(flag("number").is_err(), "7 is no flag");
    let number = |name| file.get(&Key::number("", name));
    assert_eq!(number("number")?, Some(7), "number");
    assert!(number("on").is_err(), "true is no number");

    let mut file = ConfigFile::new();
    file.set(&Key::flag("", "flag"), &true)?;
    file.set(&Key::boolean("", "boolean"), &true)?;
    file.set(&Key::number("", "number"), &u32::MAX)?;
    assert_eq!(
        file.to_string(),
        "flag=1\nboolean=true\nnumber=4294967295\n",
        "written values"
    );
    Ok(())
}

#[test]
fn the_debug_text_has_no_values() {
    let file = ConfigFile::from("password=secret\n");
    assert_eq!(format!("{file:?}"), "ConfigFile(1 lines)", "debug text");
}
