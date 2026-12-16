use std::{collections::HashSet, sync::Arc, time::Duration};
use thufur_guest::protocol::message::{MediaCommand, Playback, Player};

pub enum Update {
    Player(u32, Player, Option<Arc<[u8]>>),
    Gone(u32),
}

pub type Commands = fn(u32, MediaCommand);

pub fn rate(player: &Player) -> f64 {
    f64::from(player.rate.unwrap_or(1000)) / 1000.0
}

/// The guest's sample was already `age` microseconds old when it arrived.
pub fn position_us(player: &Player, elapsed: Duration) -> Option<f64> {
    let (position, age) = player.position_us?;
    let mut position = position as f64;
    if player.playback == Some(Playback::Playing) {
        position += (age as f64 + elapsed.as_micros() as f64) * rate(player);
    }
    Some(position.min(player.duration_us.unwrap_or(u64::MAX) as f64))
}

#[derive(Default)]
pub struct Players {
    playing: HashSet<u32>,
}

impl Players {
    /// The last session to start playing keeps the controls through a pause.
    pub fn select(&mut self, current: Option<u32>, update: Update) -> Option<Update> {
        let (number, playing) = match &update {
            Update::Player(number, player, _) => {
                (*number, player.playback == Some(Playback::Playing))
            }
            Update::Gone(number) => (*number, false),
        };
        let began = if playing {
            self.playing.insert(number)
        } else {
            self.playing.remove(&number);
            false
        };
        (began || current == Some(number)).then_some(update)
    }
}

#[test]
fn only_playing_advances_the_sample_at_the_reported_rate() {
    let mut player = Player {
        position_us: Some((100, 30)),
        rate: Some(1500),
        playback: Some(Playback::Paused),
        ..Player::default()
    };
    let elapsed = Duration::from_micros(10);
    assert_eq!(position_us(&player, elapsed), Some(100.0));
    player.playback = Some(Playback::Playing);
    assert_eq!(position_us(&player, elapsed), Some(160.0));
    player.duration_us = Some(150);
    assert_eq!(position_us(&player, elapsed), Some(150.0));
}
