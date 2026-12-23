//! Commands and ports, and what the types promise.

use proptest as _;
use thiserror as _;

use kiss_tnc::{KissCommand, KissDecoder, KissError, KissFrame, KissPort};

#[test]
fn every_command_has_its_number() {
    for (byte, command) in [
        (0x00, KissCommand::Data),
        (0x01, KissCommand::TxDelay),
        (0x02, KissCommand::Persistence),
        (0x03, KissCommand::SlotTime),
        (0x04, KissCommand::TxTail),
        (0x05, KissCommand::FullDuplex),
        (0x06, KissCommand::SetHardware),
        (0xFF, KissCommand::Return),
    ] {
        assert_eq!(KissCommand::try_from(byte), Ok(command));
        assert_eq!(command.as_byte(), byte);
        assert_eq!(u8::from(command), byte);
    }
    for byte in 0x07..0xFF {
        assert_eq!(
            KissCommand::try_from(byte),
            Err(KissError::UnknownCommand(byte)),
            "the error names the whole byte",
        );
    }
}

#[test]
fn ports_have_the_numbers_0_to_15() {
    assert_eq!(KissPort::new(0), Ok(KissPort::ZERO));
    assert_eq!(KissPort::new(15), Ok(KissPort::MAX));
    assert_eq!(KissPort::MAX.get(), 15);
    assert_eq!(u8::from(KissPort::MAX), 15);
    assert_eq!(KissPort::default(), KissPort::ZERO);
    for number in [16, 255] {
        assert_eq!(KissPort::new(number), Err(KissError::InvalidPort(number)));
        assert_eq!(
            KissPort::try_from(number),
            Err(KissError::InvalidPort(number))
        );
    }
}

#[test]
fn public_types_support_cross_thread_ownership_and_borrowing() {
    fn assert_send_sync<T: Send + Sync>() {}

    assert_send_sync::<KissCommand>();
    assert_send_sync::<KissDecoder>();
    assert_send_sync::<KissError>();
    assert_send_sync::<KissFrame>();
    assert_send_sync::<KissPort>();
}

#[test]
fn error_diagnostics_are_copyable_values() {
    fn assert_copy<T: Copy>() {}

    assert_copy::<KissError>();
}
