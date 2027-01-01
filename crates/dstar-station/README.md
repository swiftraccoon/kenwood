# dstar-station

A D-STAR station for your program: it links to a reflector and passes the calls
on between the reflector and your radio. For Tokio programs, with any modem that
speaks the MMDVM protocol. A Kenwood TM-D750 or TH-D75 in Terminal Mode is one.

## Start

This function links to module C of the reflector REF030 and prints who talks.
`modem` is the open connection to a radio that is a D-STAR modem already.

```rust,no_run
use dstar_station::{DstarStation, StationConfig};
use kenwood_transport::Transport;

async fn run(
    modem: impl Transport + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    let station = DstarStation::new(StationConfig::new("N0CALL".parse()?));
    station.link(&"REF030C".parse()?).await?;
    station.attach(modem).await?;
    loop {
        println!("{}", station.next_event().await?);
    }
}
```

It prints lines such as these:

```text
W1AW/ID51 talks.
W1AW/ID51 sends the text: Hello from the car
W1AW/ID51 ended after 12.4 seconds.
The radio talks as N0CALL.
```

To talk, set the destination of the radio to `CQCQCQ`, press PTT and speak.

[`kenwood-tmd750`] makes a TM-D750 a modem, and puts its settings back at the
end. Its example `reflector` is a whole program.

The station works in a task of its own. The voice goes on while your program
does something else, and a link that you make early is still there when the
radio has started again as a modem. `next_event` waits until there is something
to report. An error means that the modem has failed; everything else is an
event, which prints as a sentence.

[`kenwood-tmd750`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750

## Name a reflector

A reflector is its name with the letter of a module, in any letter case. The
addresses of the REF reflectors are known here. For the others, give one:

```rust
use dstar_station::Reflector;

let known: Reflector = "REF030C".parse()?;
let other = "XRF012A".parse::<Reflector>()?.at("xrf012.example.org".parse()?);
let own_port = "DCS001A".parse::<Reflector>()?.at("192.0.2.7:30052".parse()?);
# drop((known, other, own_port));
# Ok::<(), Box<dyn std::error::Error>>(())
```

`B:REF030C` links from module B of your station. Without `B:`, the station uses
the module with the same letter as that of the reflector.

REF reflectors take only callsigns that are registered for D-STAR. When the
login fails, the link is made all the same, and `StationEvent::LoginFailed`
tells you.

## Change the link

`link` ends the present link and makes another one, and `unlink` only ends it.
Both work at any time, with or without a modem, also while another part of your
program waits for events. Nothing else ends a link but the reflector or a silent
network:

```rust
use dstar_station::{DstarStation, StationEvent};

async fn stay_linked(station: &DstarStation) -> Result<(), Box<dyn std::error::Error>> {
    loop {
        let event = station.next_event().await?;
        println!("{event}");
        if let StationEvent::LinkLost { reflector, .. } = event {
            station.link(&reflector).await?;
        }
    }
}
```

## Follow what is dialed at the radio

A radio can ask for a link with the destination of a call: `REF030CL` for a link
to REF030 C, `U` for the end of the link, `I` for what is linked, and `L` for
the reflector that your program has linked itself. The single letters stand in
the eighth place, after seven spaces. Each reaches your program as an event, and
`follow` does what it asks for:

```rust
use dstar_station::{DstarStation, StationEvent};

async fn obey(station: &DstarStation, event: StationEvent) {
    if let StationEvent::Dialed(command) = event {
        match station.follow(&command).await {
            Ok(state) => println!("{state}"),
            Err(error) => println!("{error}"),
        }
    }
}
```

The radio gets the answer, too, as a short call without voice that carries the
text `Linked to REF030C`.

A command names no address. For reflectors other than REF, the station knows
those that your program has linked, and those in `StationConfig::hosts`:

```rust
use dstar_gateway_core::ProtocolKind;
use dstar_gateway_core::hosts::parse_hosts_file;
use dstar_station::StationConfig;

let file = "XRF012  xrf012.example.org\n"; // or read DExtra_Hosts.txt
let mut config = StationConfig::new("N0CALL".parse()?);
config.hosts.extend(parse_hosts_file(file, ProtocolKind::DExtra)?);
# drop(config);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## End

`stop` ends the call that is running, closes the modem and ends the link.
`detach` closes only the modem. When the station is dropped, it does the same as
`stop` in the background, as long as the runtime goes on.

## Use a modem of your own

`attach` knows the two Kenwood radios. For another modem, make a `DstarModem`
with the configuration that it needs, and hand that over:

```rust,no_run
use dstar_station::DstarStation;
use mmdvm::dstar::{DstarModem, DstarModemConfig};
use mmdvm::{AsyncModem, DstarConfiguration, SignalLevel, SignalLevels, TxDelay};

async fn attach_hotspot<S: mmdvm::Transport + 'static>(
    station: &DstarStation,
    stream: S,
) -> Result<(), Box<dyn std::error::Error>> {
    let configuration = DstarConfiguration::mmdvm_v2(
        TxDelay::new(10)?, // 100 ms
        SignalLevels {
            receive: SignalLevel::new(128),
            transmit: SignalLevel::new(128),
        },
    );
    let own = DstarModemConfig::new("N0CALL")?.with_echo();
    let modem = DstarModem::initialize(AsyncModem::spawn(stream), own, configuration)
        .await
        .map_err(|(_modem, error)| error)?;
    station.attach_modem(modem).await?;
    Ok(())
}
```

**Such a modem transmits** what comes from the reflector, the echo, and the
answers to commands.

## Who hears what

- While the radio talks, it gets nothing. A call on the reflector that lasts
  longer is heard from there on.
- Only calls to `CQCQCQ` go to the reflector. A call to `E` in the eighth place
  is repeated to the radio, unless `StationConfig::echo` is off.
- Voice that is lost on the way is replaced by silence. A call whose end is lost
  is over when the next one begins, or after two seconds of silence.
- Without a modem, the station keeps its link and tells nothing of the calls.

## Limits

- Tried with a radio: a TM-D750 with firmware 1.03 and a reflector on the same
  computer. A call that PTT began arrived there, and one from there was passed
  on to the radio. With a reflector on the internet, an earlier version passed
  calls on to a radio with firmware 1.02.
- The link goes to one module of one reflector at a time.
- `StationEvent::Missed` counts the events that were lost because the program
  had not taken the last 256.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
