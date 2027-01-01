# A program of your own

The crates are not published, so `Cargo.toml` names the repository. Their API
changes without notice; `rev` keeps your program at one commit.

```toml
[dependencies]
dstar-gateway = { git = "https://github.com/swiftraccoon/kenwood", rev = "COMMIT" }
dstar-gateway-core = { git = "https://github.com/swiftraccoon/kenwood", rev = "COMMIT" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

This program prints who talks, and the text that comes with the voice:

```rust,no_run
use dstar_gateway::tokio_shell::{Connector, LinkTarget};
use dstar_gateway_core::{
    ClientProtocol, Event, FrameSequence, Module, SlowData, SlowDataCollector,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let target = LinkTarget {
        protocol: ClientProtocol::DExtra,
        endpoint: "127.0.0.1:30001".parse()?,
        callsign: "N0CALL".parse()?,
        local_module: Module::B,
        reflector_module: Module::A,
    };
    let mut link = Connector::new().connect(&target).await?;
    let mut slow_data = SlowDataCollector::new();
    while let Some(event) = link.session.next_event().await {
        match event {
            Event::VoiceStart { header, .. } => {
                println!("{} calls {}", header.my_call, header.ur_call);
                slow_data = SlowDataCollector::new(); // one for each stream
            }
            Event::VoiceFrame { seq, frame, .. } => {
                let Some(sequence) = FrameSequence::new(seq) else {
                    continue;
                };
                for received in slow_data.push(sequence, frame.slow_data) {
                    if let Ok(SlowData::Text(text)) = received {
                        println!("  {text}");
                    }
                }
            }
            Event::Disconnected { reason } => println!("The link ended: {reason}."),
            _ => {}
        }
    }
    link.session.join().await?; // the error, if the socket failed
    Ok(())
}
```

Take events as fast as they come. While 256 of them wait, the session receives
nothing and sends no keepalives, and the reflector gives the link up.

## Where to go on

| To | See |
|---|---|
| link to a reflector by its name | `ProtocolKind::from_reflector_prefix`, `ClientProtocol::for_reflector` |
| send voice | the example `send_voice` |
| read positions | the example `dprs_positions` |
| link again after a failure | the example `reconnect` |
| hear the voice | the crate [`mbelib-rs`](https://github.com/swiftraccoon/kenwood/tree/main/crates/mbelib-rs), which turns a frame into sound |
| do without Tokio | the feature `blocking` and the example of that name |
| run a reflector | the crate [`dstar-gateway-server`](https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-gateway-server) |

The examples are in
[`crates/dstar-gateway/examples`](https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-gateway/examples).
