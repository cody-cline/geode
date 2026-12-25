//! What a sandboxed game on Windows hears of the controllers there are.
//!
//! Some versions of Windows show a program in a container none at all: Server
//! 2022 does that, while 11 and Server 2025 show every one. Nobody asks Windows
//! which it is. The agent looks, and asks here only while the game has found none
//! by itself (`Plugged` in `agent/`).
//!
//! Each time it asks it says how strongly every controller is to shake, and
//! hears what kind each is, which of its buttons are down, and where its sticks
//! and triggers are. Nothing else goes either way.

use std::io::Result;
use std::sync::Once;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use windows::Foundation::EventHandler;
use windows::Gaming::Input::{Gamepad, GamepadButtons, GamepadReading, GamepadVibration, RawGameController};

use super::discord::Listener;

/// As many as Windows itself has had for games since the first Xbox controller.
const SLOTS: usize = 4;

/// How long Windows has to say what kind a controller is, which it can be a
/// moment late with. A mod that hears one thing and then another loses it.
const SAYS_WITHIN: Duration = Duration::from_secs(1);

/// What the buttons are called here, and the bits that the agent knows them by,
/// which are those of XInput.
const BUTTONS: [(GamepadButtons, u16); 14] = [
    (GamepadButtons::DPadUp, 0x0001),
    (GamepadButtons::DPadDown, 0x0002),
    (GamepadButtons::DPadLeft, 0x0004),
    (GamepadButtons::DPadRight, 0x0008),
    (GamepadButtons::Menu, 0x0010),
    (GamepadButtons::View, 0x0020),
    (GamepadButtons::LeftThumbstick, 0x0040),
    (GamepadButtons::RightThumbstick, 0x0080),
    (GamepadButtons::LeftShoulder, 0x0100),
    (GamepadButtons::RightShoulder, 0x0200),
    (GamepadButtons::A, 0x1000),
    (GamepadButtons::B, 0x2000),
    (GamepadButtons::X, 0x4000),
    (GamepadButtons::Y, 0x8000),
];

/// Tell whoever connects to `game` about the controllers, one after the other:
/// a game has one agent.
pub async fn hand_in(mut game: Listener) {
    while let Ok(one) = game.next().await {
        let _ = answer(one).await;
    }
}

async fn answer(mut game: impl AsyncRead + AsyncWrite + Unpin) -> Result<()> {
    // Windows now and then misses one that is plugged in again, for a program
    // that asks which there are and has never listened for them.
    static LISTENS: Once = Once::new();
    LISTENS.call_once(|| {
        let _ = Gamepad::GamepadAdded(&EventHandler::new(|_, _| Ok(())));
    });
    let mut plugged = Plugged::default();
    loop {
        let mut shakes = [0; SLOTS * 4];
        game.read_exact(&mut shakes).await?;
        let all = plugged.turn(&shakes);
        game.write_all(&all).await?;
    }
}

/// The controllers, each with its place for as long as it is there.
#[derive(Default)]
struct Plugged([Option<One>; SLOTS]);

struct One {
    pad: Gamepad,
    since: Instant,
    /// Its maker's number and its own.
    kind: Option<(u16, u16)>,
    /// How it was last told to shake.
    shakes: [u8; 4],
}

impl Plugged {
    fn turn(&mut self, shakes: &[u8]) -> Vec<u8> {
        let all = Gamepad::Gamepads();
        let mut now = format!("{:?}", all.as_ref().map(|it| it.Size()));
        let there: Vec<Gamepad> = all.map(|all| all.into_iter().collect()).unwrap_or_default();
        now += &format!(" there {} raws {:?}", there.len(), RawGameController::RawGameControllers().and_then(|it| it.Size()));
        for pad in &there {
            now += &format!(" reads {:?} raw {:?}", pad.GetCurrentReading().map(|_| ()), RawGameController::FromGameController(pad).and_then(|raw| raw.HardwareVendorId()));
        }
        now += &format!(" shakes {shakes:?}");
        static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
        let mut last = LAST.lock().unwrap();
        if *last != now {
            use std::io::Write;
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() % 1000.0;
            let _ = writeln!(std::fs::OpenOptions::new().create(true).append(true).open("C:\\vigem\\geode.txt").unwrap(), "{at:.2} {now}");
            *last = now;
        }
        drop(last);
        for slot in &mut self.0 {
            *slot = slot.take().filter(|one| there.contains(&one.pad));
        }
        for pad in there {
            let known = self.0.iter().flatten().any(|one| one.pad == pad);
            if let (false, Some(free)) = (known, self.0.iter_mut().find(|slot| slot.is_none())) {
                *free = Some(One { pad, since: Instant::now(), kind: None, shakes: [0; 4] });
            }
        }
        for (slot, wanted) in self.0.iter_mut().zip(shakes.chunks_exact(4)) {
            if let Some(one) = slot.as_mut().filter(|one| one.shakes != wanted) {
                one.shakes.copy_from_slice(wanted);
                shake(&one.pad, &one.shakes);
            }
        }
        let heard = |slot: &mut Option<One>| slot.as_mut().and_then(One::heard).unwrap_or_default();
        self.0.iter_mut().flat_map(heard).collect()
    }
}

/// A game that is over does not say that it is to stop.
impl Drop for Plugged {
    fn drop(&mut self) {
        for one in self.0.iter().flatten().filter(|one| one.shakes != [0; 4]) {
            shake(&one.pad, &[0; 4]);
        }
    }
}

fn shake(pad: &Gamepad, how: &[u8; 4]) {
    let strength = |low, high| f64::from(u16::from_le_bytes([low, high])) / f64::from(u16::MAX);
    let how = GamepadVibration {
        LeftMotor: strength(how[0], how[1]),
        RightMotor: strength(how[2], how[3]),
        ..Default::default()
    };
    // Not every one can.
    let _ = pad.SetVibration(how);
}

impl One {
    fn heard(&mut self) -> Option<[u8; 16]> {
        // By this a mod shows the right pictures of its buttons.
        self.kind = self.kind.or_else(|| {
            let raw = RawGameController::FromGameController(&self.pad).ok()?;
            Some((raw.HardwareVendorId().ok()?, raw.HardwareProductId().ok()?))
        });
        if self.since.elapsed() > SAYS_WITHIN {
            // An Xbox one, then.
            self.kind.get_or_insert((0x045e, 0x02ff));
        }
        Some(told(self.kind?, &self.pad.GetCurrentReading().ok()?))
    }
}

/// One controller as the agent reads it: its maker's number and its own, and
/// then what XInput has of one.
fn told((vendor, product): (u16, u16), reading: &GamepadReading) -> [u8; 16] {
    let down = BUTTONS.iter().filter(|(button, _)| reading.Buttons.contains(*button));
    let trigger = |at: f64| (at * 255.0).round() as u8;
    let stick = |at: f64| ((at * 32767.0).round() as i16).to_le_bytes();
    let mut all = Vec::with_capacity(16);
    all.extend(vendor.to_le_bytes());
    all.extend(product.to_le_bytes());
    all.extend(down.fold(0, |all, (_, bit)| all | bit).to_le_bytes());
    all.extend([trigger(reading.LeftTrigger), trigger(reading.RightTrigger)]);
    all.extend(stick(reading.LeftThumbstickX));
    all.extend(stick(reading.LeftThumbstickY));
    all.extend(stick(reading.RightThumbstickX));
    all.extend(stick(reading.RightThumbstickY));
    all.try_into().expect("sixteen of them")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_controller_is_told_the_way_the_agent_reads_it() {
        let reading = GamepadReading {
            Buttons: GamepadButtons::A | GamepadButtons::DPadLeft | GamepadButtons::Paddle1,
            LeftTrigger: 1.0,
            RightTrigger: 0.5,
            LeftThumbstickX: -1.0,
            LeftThumbstickY: 1.0,
            ..Default::default()
        };
        let told = told((0x054c, 0x05c4), &reading);
        assert_eq!(told[..8], [0x4c, 0x05, 0xc4, 0x05, 0x04, 0x10, 255, 128]);
        assert_eq!(told[8..], [0x01, 0x80, 0xff, 0x7f, 0, 0, 0, 0]);
    }

    #[tokio::test]
    async fn a_game_is_answered_each_time_it_asks_and_no_longer_than_it_is_there() {
        let (mut game, geode) = tokio::io::duplex(1024);
        let over = tokio::spawn(answer(geode));
        for _ in 0..3 {
            game.write_all(&[0; SLOTS * 4]).await.unwrap();
            // Whoever runs this may have one plugged in.
            game.read_exact(&mut [0; SLOTS * 16]).await.unwrap();
        }
        drop(game);
        over.await.unwrap().unwrap_err();
    }
}
