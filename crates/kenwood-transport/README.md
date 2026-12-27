# kenwood-transport

Carries bytes between an async Rust program and a device: over a serial port,
over Bluetooth on macOS and Linux, or along a script in a test. All connections
share the trait `Transport`, and `StreamAdapter` makes a Tokio stream of any of
them.

The crate does not know which device it talks to, and it has no commands. For a
Kenwood radio, use [`kenwood-thd75`] or [`kenwood-tmd750`], which have both.

[`kenwood-thd75`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75
[`kenwood-tmd750`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750

## Start

```toml
[dependencies]
kenwood-transport = { git = "https://github.com/swiftraccoon/kenwood" }
tokio = { version = "1", features = ["macros", "rt-multi-thread", "time"] }
```

This program sends a command and collects the answer. It runs without a device,
because `MockTransport` plays one:

```rust
use kenwood_transport::{MockTransport, Transport, TransportError};

/// Sends a command and returns the answer, which ends with a carriage return.
async fn ask(
    device: &mut impl Transport,
    command: &[u8],
) -> Result<Vec<u8>, TransportError> {
    device.write(command).await?;
    let mut answer = Vec::new();
    let mut buffer = [0; 64];
    while !answer.ends_with(b"\r") {
        let count = device.read(&mut buffer).await?;
        if count == 0 {
            let ended = std::io::ErrorKind::UnexpectedEof.into();
            return Err(TransportError::Disconnected(ended));
        }
        answer.extend(&buffer[..count]);
    }
    Ok(answer)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut device = MockTransport::new();
    device.expect(b"PING\r", b"PONG\r");

    assert_eq!(ask(&mut device, b"PING\r").await?, b"PONG\r");
    device.assert_complete();
    Ok(())
}
```

The script can also have an answer in pieces, a delay, the end of the connection
or silence. The same `ask` works with every connection of this table:

| Connection | Type | Feature |
| --- | --- | --- |
| Serial port, also over USB | `SerialTransport` | `serial`, on by default |
| Bluetooth on macOS | `bluetooth::BluetoothTransport` | `native-bluetooth` |
| Bluetooth on Linux | `bluetooth::RfcommTransport` | `native-bluetooth` |
| Bluetooth on Windows | `SerialTransport` with its COM port | `serial` |
| Script for a test | `MockTransport` | none |
| Your own | a type that implements `Transport` | none |

## Open a serial port

```rust,no_run
# #[cfg(feature = "serial")]
# async fn example() -> Result<(), Box<dyn std::error::Error>> {
use std::num::NonZeroU32;
use kenwood_transport::serial::{CloseMode, FlowControl, LineState, SerialOptions};
use kenwood_transport::{SerialTransport, Transport};

let options = SerialOptions {
    baud: NonZeroU32::new(9_600).ok_or("no baud rate")?,
    flow_control: FlowControl::None,
    dtr: LineState::Preserve,
    rts: LineState::Preserve,
    close_mode: CloseMode::Shutdown,
};
let mut port = SerialTransport::open("/dev/cu.usbmodem101", options)?;
port.write(b"PING\r").await?;
port.close().await?;
# Ok(())
# }
```

## Connect over Bluetooth

Pair the device with the computer first. On Linux, `RfcommTransport::connect`
takes its address and a channel, which `RfcommTransport::serial_port_channel`
finds. On macOS, opening blocks its thread, and one program can hold one
connection:

```rust,no_run
# #[cfg(all(feature = "native-bluetooth", target_os = "macos"))]
# async fn example() -> Result<(), Box<dyn std::error::Error>> {
use kenwood_transport::bluetooth::{
    BluetoothDeviceSelector, BluetoothOpenCancellation, BluetoothService,
    BluetoothTransport,
};

let device = tokio::task::spawn_blocking(|| {
    let device = BluetoothDeviceSelector::Address("00:11:22:33:44:55".parse()?);
    let cancellation = BluetoothOpenCancellation::new();
    BluetoothTransport::open(&device, BluetoothService::SerialPort, &cancellation)
})
.await??;
# Ok(())
# }
```

## Use it as a Tokio stream

`StreamAdapter` is for code that takes `AsyncRead` and `AsyncWrite`. When you
are done, it returns the transport:

```rust
use kenwood_transport::{MockTransport, StreamAdapter, Transport};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut device = MockTransport::new();
    device.expect(b"PING\r", b"PONG\r");
    device.pend_when_empty();

    let mut stream = StreamAdapter::new(device);
    stream.write_all(b"PING\r").await?;
    let mut answer = [0; 5];
    stream.read_exact(&mut answer).await?;
    assert_eq!(&answer, b"PONG\r");

    let mut device = stream.shutdown_and_recover().await?;
    device.close().await?;
    Ok(())
}
```

Something that takes a connection may keep it, or drop it when it fails. `lend`
gives it one that you can take back at any time.

## Limits

- A finished write means that the computer has taken the bytes. Whether the
  device has them, only its answer tells.
- After a write that failed or was dropped, the device can have a part of the
  command. Bring it to a known state before you send the command again.
- Reads wait without a deadline. Put `tokio::time::timeout` around them.
- `default-features = false` leaves out the serial port.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
