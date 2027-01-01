//! Reading operations from words, and planning them.

use super::*;
use crate::test_folder::TestFolder;

fn parse(text: &str) -> Result<ChannelOperation, ChannelOperationError> {
    ChannelOperation::parse(&text.split_whitespace().collect::<Vec<_>>())
}

fn plan(image: &MemoryImage, text: &str) -> Result<ChannelPlan, BoxError> {
    let ChannelOperation::Change(edit) = parse(text)? else {
        return Err(format!("{text} changes nothing").into());
    };
    Ok(edit.plan(image)?)
}

fn apply(image: &mut MemoryImage, text: &str) -> TestResult {
    plan(image, text)?.apply_to_image(image)?;
    Ok(())
}

#[test]
fn each_example_is_an_operation_of_its_own() -> TestResult {
    let mut operations = Vec::new();
    for example in ChannelOperation::EXAMPLES {
        let operation = parse(example).map_err(|error| format!("{example}: {error}"))?;
        assert!(!operations.contains(&operation), "{example} comes twice");
        operations.push(operation);

        let name = example.split(' ').next().unwrap_or(example);
        let error = parse(&format!("{name} = = =")).err();
        assert!(error.is_some(), "{name} takes any words");
    }
    Ok(())
}

#[test]
fn wrong_words_are_told_without_a_look_at_the_files() -> TestResult {
    for (text, expected) in [
        ("", "there is no channel operation \"\""),
        ("nosuch 42", "there is no channel operation \"nosuch\""),
        ("show", "like \"show 42\""),
        ("show 42 43", "like \"show 42\""),
        ("show 1000", "channel 1000 out of range"),
        ("groups 2", "like \"groups\""),
        ("edit x group=2", "\"x\" is invalid"),
        ("edit 42 nosuch=2", "nosuch"),
        ("edit 42", "at least one channel setting"),
        ("bulk 42", "like \"bulk 42-46 80 "),
        ("bulk group=2", "at least one channel"),
        ("reorder", "like \"reorder 42=43 "),
        ("reorder 42", "like \"reorder 42=43 "),
        ("sort nosuch 42", "channel order"),
        ("delete", "at least one channel"),
        ("resolve 42 43", "like \"resolve keep 42 remove "),
        ("restore old.bin 42-41", "must ascend"),
        ("group 2", "like \"group 2="),
        ("group 2=seventeen_letters", "channel name"),
        ("group-restore old.bin", "like \"group-restore old.d75 "),
        ("group-restore old.bin 30", "memory group 30"),
        ("import list.csv", "like \"import list.csv "),
        ("import list.csv 2", "like \"import list.csv "),
        ("import list.csv 1=42", "a number from 2"),
        ("import list.csv x=42", "a number from 2"),
        ("correct list.csv 42", "like \"correct list.csv "),
        ("correct list.csv 42=nosuch", "input, tone or both"),
    ] {
        let error = parse(text)
            .err()
            .ok_or_else(|| format!("{text} is taken for an operation"))?
            .to_string();
        assert!(error.contains(expected), "{text}: {error}");
    }
    Ok(())
}

#[test]
fn names_and_paths_can_have_spaces() -> TestResult {
    assert_eq!(
        parse("restore my%20old.d75 42")?,
        ChannelOperation::Change(ChannelEdit::Restore {
            backup: "my old.d75".into(),
            channels: vec![RegularChannel::new(42)?],
        })
    );
    assert_eq!(
        parse("rows 100%25%20fm.csv")?,
        ChannelOperation::Rows("100% fm.csv".into())
    );
    assert_eq!(
        parse("group 2=City%20Park 3=")?,
        ChannelOperation::Change(ChannelEdit::NameGroups(vec![
            (MemoryGroup::new(2)?, ChannelDisplayName::new("City Park")?),
            (MemoryGroup::new(3)?, ChannelDisplayName::new("")?),
        ]))
    );
    Ok(())
}

/// The channels in use, such as `7=LOCAL 8=ZULU`.
fn used(image: &MemoryImage) -> Result<String, MemoryError> {
    let channels = image.channels().all()?;
    let names = channels
        .iter()
        .filter(|channel| channel.is_programmed())
        .map(|channel| format!("{}={}", channel.number(), channel.name()));
    Ok(names.collect::<Vec<_>>().join(" "))
}

#[test]
fn each_change_does_what_its_words_say() -> TestResult {
    let mut image = blank()?;
    for (text, expected) in [
        ("create 0 band=vhf hz=145000000 name=LOCAL", "0=LOCAL"),
        ("move 0 7", "7=LOCAL"),
        ("copy 7 8", "7=LOCAL 8=LOCAL"),
        ("edit 7 name=ZULU", "7=ZULU 8=LOCAL"),
        ("copy 8 11", "7=ZULU 8=LOCAL 11=LOCAL"),
        ("reorder 7=8 8=11 11=7", "7=LOCAL 8=ZULU 11=LOCAL"),
        ("sort name 7-8,11", "7=LOCAL 8=LOCAL 11=ZULU"),
        ("bulk 7-8 11 name=SAME", "7=SAME 8=SAME 11=SAME"),
        ("resolve keep 8 remove 7", "8=SAME 11=SAME"),
        ("delete 8,11", ""),
    ] {
        apply(&mut image, text)?;
        assert_eq!(used(&image)?, expected, "after {text}");
    }
    Ok(())
}

#[test]
fn a_change_reads_the_file_that_its_words_name() -> TestResult {
    let folder = TestFolder::new()?;
    let word = |name: &str| {
        let path = folder.path().join(name).display().to_string();
        path.replace('%', "%25").replace(' ', "%20")
    };
    let mut old = blank()?;
    apply(&mut old, "create 42 band=vhf hz=145000000 name=OLD")?;
    apply(&mut old, "group 2=Club")?;
    std::fs::write(folder.path().join("my old.bin"), old.as_raw())?;
    let backup = word("my old.bin");

    let mut image = blank()?;
    apply(&mut image, &format!("restore {backup} 42"))?;
    assert_eq!(used(&image)?, "42=OLD", "the channel of the backup");
    apply(&mut image, &format!("group-restore {backup} 2"))?;
    let group = image.channels().group_name(MemoryGroup::new(2)?)?;
    assert_eq!(group.as_str(), "Club", "the name in the backup");

    let export = concat!(
        "Output Freq,Input Freq,Offset,Uplink Tone,Downlink Tone,Call,",
        "Location,County,State,Modes,Digital Access\n",
        "145.1,144.5,-,100.0,,W1AW,Example,,,FM,\n",
    );
    std::fs::write(folder.path().join("my list.csv"), export)?;
    let list = word("my list.csv");
    apply(&mut image, &format!("import {list} 2=5"))?;
    assert_eq!(used(&image)?, "5=W1AW 42=OLD", "the repeater of line 2");
    apply(&mut image, "edit 5 offset=500000")?;
    apply(&mut image, &format!("correct {list} 5=input"))?;
    let channel = image.channels().get(RegularChannel::new(5)?)?;
    let record = channel.programmed().ok_or("channel 5 is empty")?;
    assert_eq!(
        record.transmit_offset_or_frequency,
        Frequency::new(600_000),
        "the offset of the list"
    );

    let missing = word("nosuch");
    for text in [
        format!("restore {missing} 42"),
        format!("group-restore {missing} 2"),
        format!("import {missing} 2=6"),
        format!("correct {missing} 5=tone"),
    ] {
        let error = plan(&image, &text)
            .err()
            .ok_or_else(|| format!("{text}: there is no such file"))?
            .to_string();
        assert!(error.contains("nosuch"), "{text}: {error}");
    }
    Ok(())
}
