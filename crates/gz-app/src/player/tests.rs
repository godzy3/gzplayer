use super::*;

use std::cell::RefCell;
use std::collections::VecDeque;

use gz_library::{AlbumOverrides, Library, Track};

struct FakeEngine {
    commands: RefCell<Vec<Command>>,
    events: RefCell<VecDeque<Event>>,
    status: RefCell<Status>,
}

impl FakeEngine {
    fn new() -> Self {
        Self {
            commands: RefCell::default(),
            events: RefCell::default(),
            status: RefCell::new(Status {
                id: None,
                state: PlayState::Stopped,
                position: Duration::ZERO,
                duration: None,
                volume: 0.8,
            }),
        }
    }

    fn emit(&self, event: Event) {
        self.events.borrow_mut().push_back(event);
    }

    fn take(&self) -> Vec<Command> {
        self.commands.take()
    }
}

impl PlaybackEngine for FakeEngine {
    fn send(&self, command: Command) {
        self.commands.borrow_mut().push(command);
    }

    fn try_recv(&self) -> Option<Event> {
        self.events.borrow_mut().pop_front()
    }

    fn status(&self) -> Status {
        self.status.borrow().clone()
    }
}

fn item(pid: &str) -> PlayItem {
    PlayItem::Library(pid.to_owned())
}

fn library(ids: &[&str], offset: u32) -> Arc<LibraryIndex> {
    let tracks = ids
        .iter()
        .zip(offset..)
        .map(|(&pid, id)| Track {
            id,
            persistent_id: pid.to_owned(),
            name: pid.to_owned(),
            playable: true,
            location: Some(PathBuf::from(format!("{pid}.m4a"))),
            ..Track::default()
        })
        .collect();
    Arc::new(LibraryIndex::build(
        Library {
            tracks,
            ..Library::default()
        },
        &AlbumOverrides::default(),
    ))
}

fn engine(player: &Player<FakeEngine>) -> &FakeEngine {
    player.engine.as_ref().expect("偽エンジン")
}

fn player(ids: &[&str], start: usize, shuffle: bool) -> Player<FakeEngine> {
    let mut player = Player::new(Some(FakeEngine::new()), PlayQueue::new(), 0.8, 0);
    player.set_library(library(ids, 1));
    engine(&player).take();
    player.play(ids.iter().map(|id| item(id)).collect(), start, shuffle);
    player
}

fn load(player: &Player<FakeEngine>, expected: &str, pos: Duration, is_paused: bool) -> ItemId {
    let commands = engine(player).take();
    let [
        Command::Load {
            id,
            source: SourceSpec::File(path),
            start_at,
            paused,
        },
    ] = commands.as_slice()
    else {
        panic!("Load が 1 回必要");
    };
    assert_eq!(path, &PathBuf::from(format!("{expected}.m4a")));
    assert_eq!(*start_at, pos);
    assert_eq!(*paused, is_paused);
    *id
}

fn reserve(player: &Player<FakeEngine>, expected: &str) -> ItemId {
    let commands = engine(player).take();
    let [Command::SetNext(Some((id, SourceSpec::File(path))))] = commands.as_slice() else {
        panic!("SetNext が 1 回必要");
    };
    assert_eq!(path, &PathBuf::from(format!("{expected}.m4a")));
    *id
}

fn start(player: &mut Player<FakeEngine>, id: ItemId) {
    let fake = engine(player);
    {
        let mut status = fake.status.borrow_mut();
        status.id = Some(id);
        status.state = player.state();
        status.position = Duration::ZERO;
        status.duration = Some(Duration::from_secs(20));
    }
    fake.emit(Event::TrackStarted {
        id,
        duration: Some(Duration::from_secs(20)),
    });
    player.poll();
}

fn finish(player: &mut Player<FakeEngine>, id: ItemId) {
    let fake = engine(player);
    fake.status.borrow_mut().id = None;
    fake.status.borrow_mut().state = PlayState::Stopped;
    fake.emit(Event::Finished { id });
    player.poll();
}

fn cd_item(drive: char, track: u8) -> PlayItem {
    PlayItem::Cd {
        drive,
        disc_id: "test-disc".into(),
        track,
    }
}

#[test]
fn cd_on_same_drive_waits_until_the_current_track_ends() {
    let mut player = Player::new(Some(FakeEngine::new()), PlayQueue::new(), 0.8, 0);
    engine(&player).take();
    player.play(
        vec![cd_item('Q', 1), cd_item('Q', 2), cd_item('R', 1)],
        0,
        false,
    );
    let commands = engine(&player).take();
    let [
        Command::Load {
            id,
            source: SourceSpec::Custom(_),
            ..
        },
    ] = commands.as_slice()
    else {
        panic!("CD の音源を要求していない");
    };
    let id = *id;
    start(&mut player, id);
    assert!(engine(&player).take().is_empty());
    finish(&mut player, id);
    assert_eq!(player.queue().current(), Some(&cd_item('Q', 2)));

    let commands = engine(&player).take();
    let [
        Command::Load {
            id,
            source: SourceSpec::Custom(_),
            ..
        },
    ] = commands.as_slice()
    else {
        panic!("曲が終わってから同じドライブの次の曲を開く");
    };
    start(&mut player, *id);
    assert!(matches!(
        engine(&player).take().as_slice(),
        [Command::SetNext(Some((_, SourceSpec::Custom(_))))]
    ));
}

#[test]
fn cd_ejection_stops_playback_and_leaves_other_items_in_the_queue() {
    let mut player = Player::new(Some(FakeEngine::new()), PlayQueue::new(), 0.8, 0);
    let disc = Arc::new(Disc {
        id: "test-disc".into(),
        toc: gz_cd::Toc {
            first_track: 1,
            last_track: 1,
            tracks: vec![],
            leadout_lba: 75,
        },
    });
    player.set_disc('Q', Some(disc));
    player.play(
        vec![cd_item('Q', 1), item("a"), cd_item('R', 1), cd_item('Q', 2)],
        0,
        false,
    );
    engine(&player).take();
    player.set_disc('Q', None);
    assert_eq!(player.queue().items(), &[item("a"), cd_item('R', 1)]);
    assert_eq!(player.state(), PlayState::Stopped);
    assert!(matches!(engine(&player).take().as_slice(), [Command::Stop]));
}

#[test]
fn cd_snapshot_keeps_the_relative_shuffle_order_and_library_position() {
    let mut queue = PlayQueue::new();
    queue.set_shuffle(true, &mut |_| 0);
    queue.set_items(
        vec![
            item("a"),
            cd_item('Q', 1),
            item("b"),
            cd_item('R', 1),
            item("c"),
        ],
        2,
        &mut |_| 0,
    );
    let player = Player::<FakeEngine>::new(None, queue.clone(), 0.8, 311);
    let mut expected = Vec::new();
    while let Some(current) = queue.current() {
        if matches!(current, PlayItem::Library(_)) {
            expected.push(current.clone());
        }
        if queue.next_manual().is_none() {
            break;
        }
    }
    let mut saved = player.saved_queue();
    assert!(saved.is_consistent());
    assert_eq!(player.saved_position(), Duration::from_millis(311));
    for item in expected {
        assert_eq!(saved.current(), Some(&item));
        saved.next_manual();
    }
    assert!(
        saved
            .items()
            .iter()
            .all(|item| matches!(item, PlayItem::Library(_)))
    );
}

fn error(player: &mut Player<FakeEngine>, id: ItemId) {
    engine(player).emit(Event::Error {
        id: Some(id),
        message: "テスト用の失敗".into(),
    });
    player.poll();
}

#[test]
fn continuous_playback_advances_on_reserved_track_started() {
    let mut player = player(&["a", "b", "c"], 0, false);
    let a = load(&player, "a", Duration::ZERO, false);
    start(&mut player, a);
    let b = reserve(&player, "b");
    assert!(a < b);
    assert_eq!(player.queue().current(), Some(&item("a")));

    start(&mut player, b);
    assert_eq!(player.queue().current(), Some(&item("b")));
    let c = reserve(&player, "c");
    assert!(b < c);
    start(&mut player, c);
    assert_eq!(player.queue().current(), Some(&item("c")));
    assert!(engine(&player).take().is_empty());
    finish(&mut player, c);
    assert_eq!(player.state(), PlayState::Stopped);
    assert!(matches!(engine(&player).take().as_slice(), [Command::Stop]));
}

#[test]
fn repeat_one_reserves_same_item_with_new_id() {
    let mut player = player(&["a", "b"], 0, false);
    let a = load(&player, "a", Duration::ZERO, false);
    start(&mut player, a);
    let b = reserve(&player, "b");
    player.cycle_repeat();
    assert!(engine(&player).take().is_empty());
    player.cycle_repeat();
    let repeat = reserve(&player, "a");
    assert!(repeat > b);
    start(&mut player, repeat);
    assert_eq!(player.queue().current(), Some(&item("a")));
    assert!(reserve(&player, "a") > repeat);
    player.next();
    assert!(load(&player, "b", Duration::ZERO, false) > repeat);
}

#[test]
fn shuffle_off_cancels_reservation_and_on_creates_fresh_id() {
    let mut player = player(&["a", "b"], 1, true);
    let b = load(&player, "b", Duration::ZERO, false);
    start(&mut player, b);
    let a = reserve(&player, "a");
    player.toggle_shuffle();
    assert!(matches!(
        engine(&player).take().as_slice(),
        [Command::SetNext(None)]
    ));
    player.toggle_shuffle();
    assert!(reserve(&player, "a") > a);
    assert_eq!(player.queue().current(), Some(&item("b")));
}

#[test]
fn next_error_waits_for_finish_then_skips_failed_item() {
    let mut player = player(&["a", "b", "c"], 0, false);
    let a = load(&player, "a", Duration::ZERO, false);
    start(&mut player, a);
    let b = reserve(&player, "b");
    error(&mut player, b);
    assert!(engine(&player).take().is_empty());
    assert_eq!(player.queue().current(), Some(&item("a")));
    assert_eq!(player.state(), PlayState::Playing);

    finish(&mut player, a);
    assert!(load(&player, "c", Duration::ZERO, false) > b);
    assert_eq!(player.queue().current(), Some(&item("c")));
}

#[test]
fn current_error_advances_and_all_failed_stops_even_on_repeat_all() {
    let mut player = player(&["a", "b"], 0, false);
    player.cycle_repeat();
    let a = load(&player, "a", Duration::ZERO, false);
    error(&mut player, a);
    let b = load(&player, "b", Duration::ZERO, false);
    error(&mut player, b);
    assert_eq!(player.state(), PlayState::Stopped);
    assert!(matches!(engine(&player).take().as_slice(), [Command::Stop]));
    player.poll();
    assert!(engine(&player).take().is_empty());
}

#[test]
fn repeat_one_does_not_retry_a_broken_file_forever() {
    let mut player = player(&["a", "b"], 0, false);
    player.cycle_repeat();
    player.cycle_repeat();
    let a = load(&player, "a", Duration::ZERO, false);
    error(&mut player, a);
    let b = load(&player, "b", Duration::ZERO, false);
    error(&mut player, b);
    assert_eq!(player.state(), PlayState::Stopped);
    assert!(matches!(engine(&player).take().as_slice(), [Command::Stop]));
}

#[test]
fn stale_events_do_not_move_queue_or_report_errors() {
    let mut player = player(&["a", "b", "c"], 0, false);
    let a = load(&player, "a", Duration::ZERO, false);
    start(&mut player, a);
    let stale_b = reserve(&player, "b");
    player.next();
    let b = load(&player, "b", Duration::ZERO, false);
    start(&mut player, b);
    let c = reserve(&player, "c");
    engine(&player).emit(Event::Finished { id: a });
    engine(&player).emit(Event::TrackStarted {
        id: stale_b,
        duration: None,
    });
    error(&mut player, stale_b);
    assert_eq!(player.queue().current(), Some(&item("b")));
    assert_eq!(player.active_id(), Some(b));
    assert!(player.take_notice().is_none());
    assert!(engine(&player).take().is_empty());
    start(&mut player, c);
    assert_eq!(player.queue().current(), Some(&item("c")));
}

#[test]
fn replacing_next_at_track_boundary_uses_new_order() {
    let mut player = player(&["a", "b", "c"], 0, false);
    let a = load(&player, "a", Duration::ZERO, false);
    start(&mut player, a);
    let old = reserve(&player, "b");
    player.append(vec![item("c")], true);
    let new = reserve(&player, "c");
    start(&mut player, old);
    assert!(load(&player, "c", Duration::ZERO, false) > new);
    assert_eq!(player.queue().current(), Some(&item("c")));
}

#[test]
fn previous_restarts_after_three_seconds_and_moves_at_three() {
    let mut player = player(&["a", "b"], 1, false);
    let b = load(&player, "b", Duration::ZERO, false);
    start(&mut player, b);
    engine(&player).status.borrow_mut().position = Duration::from_millis(3_001);
    player.previous();
    assert_eq!(player.queue().current(), Some(&item("b")));
    assert!(matches!(engine(&player).take().as_slice(), [Command::Seek(pos)] if pos.is_zero()));

    engine(&player).status.borrow_mut().position = Duration::from_secs(3);
    player.previous();
    assert_eq!(player.queue().current(), Some(&item("a")));
    assert!(load(&player, "a", Duration::ZERO, false) > b);
}

#[test]
fn restore_paused_and_keep_persistent_id_across_library_replacement() {
    let mut queue = PlayQueue::new();
    queue.push_back(item("missing"));
    queue.push_back(item("a"));
    queue.push_back(item("b"));
    queue.jump_to(1);
    let mut player = Player::new(Some(FakeEngine::new()), queue, 0.8, 1234);
    engine(&player).take();
    player.set_library(library(&["a", "b"], 5));
    let id = load(&player, "a", Duration::from_millis(1234), true);
    assert_eq!(player.queue().items(), [item("a"), item("b")]);
    assert_eq!(player.state(), PlayState::Paused);
    start(&mut player, id);
    reserve(&player, "b");

    player.set_library(library(&["a"], 100));
    assert_eq!(player.queue().items(), [item("a")]);
    assert_eq!(player.active_id(), Some(id));
    assert_eq!(player.position(), Duration::from_millis(1234));
    assert!(matches!(
        engine(&player).take().as_slice(),
        [Command::SetNext(None)]
    ));
}

#[test]
fn reservation_error_reported_in_finish_batch_is_skipped() {
    let mut player = player(&["a", "b", "c"], 0, false);
    let a = load(&player, "a", Duration::ZERO, false);
    start(&mut player, a);
    let b = reserve(&player, "b");
    let fake = engine(&player);
    fake.emit(Event::Finished { id: a });
    fake.emit(Event::Error {
        id: Some(b),
        message: "テスト用の予約失敗".into(),
    });
    player.poll();
    assert!(load(&player, "c", Duration::ZERO, false) > b);
}
