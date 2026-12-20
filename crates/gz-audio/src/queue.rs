//! 再生キュー（シャッフル・リピート付き）の純粋ロジック。
//!
//! 音声の再生・デコード・I/O には触れない。UI や再生エンジンから操作され、
//! 「今の曲」「次に再生する曲」「前の曲」を決めるだけの責務を持つ。
//!
//! ## 並びの持ち方
//! - `items`: 表示順（追加した順）。一覧の表示や JSON の永続化はこちらを基準にする
//! - `order`: 再生順。`items` の添字の並びで、常に `0..items.len()` の順列
//! - `cursor`: `order` 上の現在位置
//!
//! ## 不変条件
//! 1. `order` は `0..items.len()` の順列（重複も範囲外も無い）
//! 2. `shuffle` がオフのとき `order` は `0..items.len()`（＝表示順）
//! 3. `items` が空なら `cursor` は `None`、空でなければ `Some` で `cursor < order.len()`

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// リピートの種類
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RepeatMode {
    /// リピートなし（末尾で停止）
    #[default]
    Off,
    /// キュー全体を繰り返す
    All,
    /// 同じ曲を繰り返す
    One,
}

/// 「前へ」を押したときの結果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrevAction {
    /// 今の曲の頭から再生し直す（キューの位置は変わらない）
    RestartCurrent,
    /// 前の曲へ移動した
    Moved,
    /// 何も起きない（キューが空）
    None,
}

/// 再生キュー
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayQueue<T> {
    /// 表示順（追加した順）の曲
    items: Vec<T>,
    /// 再生順（`items` の添字の並び）
    order: Vec<usize>,
    /// `order` 上の現在位置。キューが空のときだけ `None`
    cursor: Option<usize>,
    /// シャッフル中かどうか
    shuffle: bool,
    /// リピートの種類
    repeat: RepeatMode,
}

impl<T: Clone + PartialEq> PlayQueue<T> {
    /// 空のキューを作る
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            order: Vec::new(),
            cursor: None,
            shuffle: false,
            repeat: RepeatMode::Off,
        }
    }

    /// キューを入れ替え、`items[start]` を今の曲にする。
    ///
    /// `shuffle` がオンなら `start` を再生順の先頭に残し、残りを混ぜる。
    /// `items` が空ならキューを空にする。`start` が範囲外なら末尾に丸める。
    pub fn set_items(&mut self, items: Vec<T>, start: usize, rng: &mut dyn FnMut(usize) -> usize) {
        self.items = items;
        let n = self.items.len();
        if n == 0 {
            self.order.clear();
            self.cursor = None;
            return;
        }
        let start = start.min(n - 1);
        if self.shuffle {
            self.order = order_with_first_shuffled(start, n, rng);
            self.cursor = Some(0);
        } else {
            self.order = (0..n).collect();
            self.cursor = Some(start);
        }
    }

    /// 今の曲
    pub fn current(&self) -> Option<&T> {
        self.current_index().and_then(|i| self.items.get(i))
    }

    /// 今の曲の `items` 上の添字
    pub fn current_index(&self) -> Option<usize> {
        let c = self.cursor?;
        self.order.get(c).copied()
    }

    /// 曲が自然に終わったときに呼ぶ。
    ///
    /// `repeat` が `One` なら同じ曲。末尾で `All` なら先頭へ（`shuffle` 中は
    /// 混ぜ直さず同じ並びのまま先頭へ）。`Off` なら `None` を返し、`cursor` は末尾のまま。
    pub fn advance_auto(&mut self) -> Option<&T> {
        if self.repeat == RepeatMode::One {
            return self.current();
        }
        let c = self.cursor?;
        let n = self.order.len();
        if c + 1 < n {
            self.cursor = Some(c + 1);
        } else if self.repeat == RepeatMode::All {
            self.cursor = Some(0);
        } else {
            // 末尾・リピートなし: 位置は変えない
            return None;
        }
        self.current()
    }

    /// `advance_auto` が返すはずの曲を、状態を変えずに返す（先読み用）
    pub fn peek_auto(&self) -> Option<&T> {
        if self.repeat == RepeatMode::One {
            return self.current();
        }
        let c = self.cursor?;
        let n = self.order.len();
        let next = if c + 1 < n {
            c + 1
        } else if self.repeat == RepeatMode::All {
            0
        } else {
            return None;
        };
        self.order
            .get(next)
            .copied()
            .and_then(|i| self.items.get(i))
    }

    /// 「次へ」ボタン。
    ///
    /// `repeat` が `One` でも次の曲へ進む。末尾では `All` なら先頭へ、
    /// `Off` / `One` なら `None`（状態は変えない）。
    pub fn next_manual(&mut self) -> Option<&T> {
        let c = self.cursor?;
        let n = self.order.len();
        if c + 1 < n {
            self.cursor = Some(c + 1);
        } else if self.repeat == RepeatMode::All {
            self.cursor = Some(0);
        } else {
            // 末尾・折り返しなし: 位置は変えない
            return None;
        }
        self.current()
    }

    /// 「前へ」ボタン。
    ///
    /// `position` が 3 秒を超えていれば今の曲の頭から（`RestartCurrent`、状態は変えない）。
    /// そうでなければ前の曲へ移動（`Moved`）。先頭では `All` なら末尾へ（`Moved`）、
    /// `Off` / `One` なら `RestartCurrent`。キューが空なら `None`。
    pub fn prev(&mut self, position: Duration) -> PrevAction {
        let Some(c) = self.cursor else {
            return PrevAction::None;
        };
        if position > Duration::from_secs(3) {
            return PrevAction::RestartCurrent;
        }
        if c > 0 {
            self.cursor = Some(c - 1);
            PrevAction::Moved
        } else if self.repeat == RepeatMode::All {
            self.cursor = Some(self.order.len().saturating_sub(1));
            PrevAction::Moved
        } else {
            PrevAction::RestartCurrent
        }
    }

    /// `items` 上の添字の曲を今の曲にする（一覧でダブルクリックしたとき）。
    /// 範囲外なら `None`（状態は変えない）。
    pub fn jump_to(&mut self, index: usize) -> Option<&T> {
        let pos = self.order.iter().position(|&i| i == index)?;
        self.cursor = Some(pos);
        self.current()
    }

    /// 末尾に追加する（`shuffle` 中は再生順の末尾に追加）。
    /// 空のキューに追加した場合、その曲が今の曲になる。
    pub fn push_back(&mut self, item: T) {
        let idx = self.items.len();
        self.items.push(item);
        self.order.push(idx);
        if self.cursor.is_none() {
            self.cursor = Some(self.order.len() - 1);
        }
    }

    /// 今の曲の直後に再生されるよう追加する。
    ///
    /// `items` では今の曲の直後、`order` でも `cursor` の直後に入る。
    /// 今の曲が無い（空）ときは末尾に追加する。
    pub fn play_next(&mut self, item: T) {
        let Some(c) = self.cursor else {
            self.push_back(item);
            return;
        };
        let Some(&cur_item) = self.order.get(c) else {
            self.push_back(item);
            return;
        };
        // items では今の曲（添字 cur_item）の直後に入れる
        let insert_at = cur_item + 1;
        self.items.insert(insert_at, item);
        for o in self.order.iter_mut() {
            if *o >= insert_at {
                *o += 1;
            }
        }
        // 再生順では今の曲の直後
        self.order.insert(c + 1, insert_at);
    }

    /// `items` 上の添字の曲を消す。
    ///
    /// 今の曲を消したら次の曲が今の曲になる（無ければ前、空なら `None`）。
    /// 戻り値は今の曲が変わったか（＝消した曲が今の曲だったか）。
    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.items.len() {
            return false;
        }
        let Some(order_pos) = self.order.iter().position(|&i| i == index) else {
            // 順列が壊れている場合の保険
            return false;
        };
        let was_current = self.cursor == Some(order_pos);
        self.items.remove(index);
        self.order.remove(order_pos);
        for o in self.order.iter_mut() {
            if *o > index {
                *o -= 1;
            }
        }
        if was_current {
            if self.order.is_empty() {
                self.cursor = None;
            } else if order_pos < self.order.len() {
                // 次の曲が今の曲になる
                self.cursor = Some(order_pos);
            } else {
                // 末尾だったので前の曲へ
                self.cursor = Some(order_pos - 1);
            }
        } else if let Some(c) = self.cursor
            && c > order_pos
        {
            self.cursor = Some(c - 1);
        }
        was_current
    }

    /// `items` 上で `from` の曲を `to` の位置へ移す（取り出して挿入する）。
    ///
    /// `shuffle` がオフなら再生順も表示順と同じように変わる。
    /// `shuffle` がオンなら再生順の曲の並び（シーケンス）は変わらない。
    /// どちらでも今の曲は同じ曲のまま。範囲外なら何もしない。
    pub fn move_item(&mut self, from: usize, to: usize) {
        let n = self.items.len();
        if from >= n || to >= n {
            return;
        }
        let cur_item = self.current_index();
        // items を移動
        let item = self.items.remove(from);
        self.items.insert(to, item);
        // 旧添字 → 新添字 の対応で order の添字を直す
        let map = index_map_after_move(n, from, to);
        for o in self.order.iter_mut() {
            *o = map[*o];
        }
        if !self.shuffle {
            // シャッフルがオフなら再生順も表示順に揃える
            self.order = (0..self.items.len()).collect();
        }
        // 今の曲の位置を合わせ直す
        self.cursor = cur_item
            .and_then(|ci| map.get(ci).copied())
            .and_then(|new_ci| self.order.iter().position(|&i| i == new_ci));
    }

    /// シャッフルのオン・オフを切り替える。
    ///
    /// オンにしたら今の曲を再生順の先頭に置き、残り（今の曲を除いた表示順）を混ぜる。
    /// オフにしたら表示順に戻し、今の曲の位置から続ける。
    /// すでに同じ状態なら何もしない（混ぜ直さない）。
    pub fn set_shuffle(&mut self, on: bool, rng: &mut dyn FnMut(usize) -> usize) {
        if self.shuffle == on {
            return;
        }
        let cur = self.current_index();
        self.shuffle = on;
        if on {
            // 今の曲を除いた表示順を Fisher–Yates で混ぜる
            let mut rest: Vec<usize> = (0..self.items.len()).filter(|&i| Some(i) != cur).collect();
            fisher_yates(&mut rest, rng);
            self.order = rest;
            if let Some(c) = cur {
                self.order.insert(0, c);
            }
            self.cursor = if self.order.is_empty() { None } else { Some(0) };
        } else {
            // 表示順に戻す
            self.order = (0..self.items.len()).collect();
            self.cursor = cur.and_then(|ci| self.order.iter().position(|&i| i == ci));
        }
    }

    /// シャッフル中かどうか
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// リピートの種類を設定する
    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    /// リピートの種類
    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    /// 表示順（追加した順）の曲
    pub fn items(&self) -> &[T] {
        &self.items
    }

    /// 再生順の曲
    pub fn play_order(&self) -> Vec<&T> {
        self.order
            .iter()
            .filter_map(|&i| self.items.get(i))
            .collect()
    }

    /// 曲数
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// 空かどうか
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 不変条件（ファイル冒頭）を満たすか。保存したファイルから戻した値の検証に使う
    pub fn is_consistent(&self) -> bool {
        let n = self.items.len();
        let mut seen = vec![false; n];
        let permutation = self.order.len() == n
            && self
                .order
                .iter()
                .all(|&i| i < n && !std::mem::replace(&mut seen[i], true));
        permutation
            && self.cursor.map_or(n == 0, |c| c < n)
            && (self.shuffle || self.order.iter().enumerate().all(|(i, &o)| i == o))
    }

    /// 全ての曲を消す（`shuffle` / `repeat` の設定は残す）
    pub fn clear(&mut self) {
        self.items.clear();
        self.order.clear();
        self.cursor = None;
    }
}

impl<T: Clone + PartialEq> Default for PlayQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Fisher–Yates で並びを混ぜる。`rng` は `0..n`（`n > 0`）の整数を返す関数
fn fisher_yates(seq: &mut [usize], rng: &mut dyn FnMut(usize) -> usize) {
    for i in (1..seq.len()).rev() {
        // 契約は 0..(i+1)。壊れた rng でも panic しないよう剰余で丸める
        let j = rng(i + 1) % (i + 1);
        seq.swap(i, j);
    }
}

/// `start` を先頭に置き、残り `n - 1` 個を混ぜた `0..n` の順列を返す
fn order_with_first_shuffled(
    start: usize,
    n: usize,
    rng: &mut dyn FnMut(usize) -> usize,
) -> Vec<usize> {
    let mut rest: Vec<usize> = (0..n).filter(|&i| i != start).collect();
    fisher_yates(&mut rest, rng);
    let mut order = Vec::with_capacity(n);
    order.push(start);
    order.extend(rest);
    order
}

/// `items` を `remove(from)` して `insert(to, …)` したときの
/// 「旧添字 → 新添字」の対応表を作る
fn index_map_after_move(n: usize, from: usize, to: usize) -> Vec<usize> {
    (0..n)
        .map(|old| {
            if old == from {
                to
            } else if from < to && from < old && old <= to {
                old - 1
            } else if from > to && to <= old && old < from {
                old + 1
            } else {
                old
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 常に 0 を返す rng
    fn rng0() -> impl FnMut(usize) -> usize {
        |_n: usize| 0usize
    }

    /// 決まった列を順に返す rng（列が尽きたら 0）
    fn seq_rng(vals: Vec<usize>) -> impl FnMut(usize) -> usize {
        let mut i = 0usize;
        move |n: usize| {
            let v = vals.get(i).copied().unwrap_or(0) % n.max(1);
            i += 1;
            v
        }
    }

    /// `order` が順列であること・`cursor` が妥当なことを確認する
    fn assert_valid(q: &PlayQueue<u32>) {
        let n = q.items.len();
        assert_eq!(q.order.len(), n);
        let mut seen = vec![false; n];
        for &i in &q.order {
            assert!(i < n, "order に範囲外の添字: {i}");
            assert!(!seen[i], "order に重複: {i}");
            seen[i] = true;
        }
        if n == 0 {
            assert!(q.cursor.is_none());
        } else {
            let c = q.cursor.expect("空でなければ cursor がある");
            assert!(c < n);
        }
    }

    /// 表示順の値を取り出す（借用を避けるため）
    fn item_values(q: &PlayQueue<u32>) -> Vec<u32> {
        q.items().to_vec()
    }

    /// 再生順の値を取り出す（借用を避けるため）
    fn order_values(q: &PlayQueue<u32>) -> Vec<u32> {
        q.play_order().into_iter().copied().collect()
    }

    // ---- 基本 ----

    #[test]
    fn new_and_default_are_empty() {
        let q = PlayQueue::<u32>::new();
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
        assert!(q.items().is_empty());
        assert!(q.play_order().is_empty());
        assert_eq!(q.current(), None);
        assert_eq!(q.current_index(), None);
        assert!(!q.shuffle());
        assert_eq!(q.repeat(), RepeatMode::Off);
        assert_valid(&q);

        let d: PlayQueue<u32> = PlayQueue::default();
        assert!(d.is_empty());
        assert_eq!(d.repeat(), RepeatMode::Off);
    }

    #[test]
    fn empty_queue_navigation_does_nothing() {
        let mut q = PlayQueue::<u32>::new();
        assert_eq!(q.peek_auto(), None);
        assert_eq!(q.advance_auto(), None);
        assert_eq!(q.next_manual(), None);
        assert_eq!(q.prev(Duration::ZERO), PrevAction::None);
        assert_eq!(q.prev(Duration::from_secs(10)), PrevAction::None);
        assert_eq!(q.jump_to(0), None);
        assert!(!q.remove(0));
        assert_valid(&q);
    }

    #[test]
    fn single_track_queue() {
        let mut q = PlayQueue::new();
        q.set_items(vec![7], 0, &mut rng0());
        assert_valid(&q);
        assert_eq!(q.current(), Some(&7));
        // Off では末尾で止まる
        assert_eq!(q.advance_auto(), None);
        assert_eq!(q.current(), Some(&7));
        // One なら同じ曲
        q.set_repeat(RepeatMode::One);
        assert_eq!(q.advance_auto(), Some(&7));
        assert_eq!(q.peek_auto(), Some(&7));
        // All でも同じ曲に戻るだけ
        q.set_repeat(RepeatMode::All);
        assert_eq!(q.advance_auto(), Some(&7));
        assert_eq!(q.next_manual(), Some(&7));
        // 先頭＝末尾なので All なら「末尾へ」Moved
        assert_eq!(q.prev(Duration::ZERO), PrevAction::Moved);
        assert_eq!(q.current(), Some(&7));
    }

    // ---- set_items ----

    #[test]
    fn set_items_plain() {
        let mut q = PlayQueue::new();
        q.set_items(vec![10, 20, 30], 1, &mut rng0());
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![10, 20, 30]);
        assert_eq!(order_values(&q), vec![10, 20, 30]);
        assert_eq!(q.current(), Some(&20));
        assert_eq!(q.current_index(), Some(1));
    }

    #[test]
    fn set_items_handles_empty_and_out_of_range_start() {
        let mut q = PlayQueue::new();
        q.set_items(Vec::new(), 3, &mut rng0());
        assert!(q.is_empty());
        assert_eq!(q.current(), None);
        assert_valid(&q);

        // start が範囲外なら末尾に丸める
        q.set_items(vec![1, 2, 3], 99, &mut rng0());
        assert_eq!(q.current(), Some(&3));
        assert_eq!(q.current_index(), Some(2));
        assert_valid(&q);
    }

    #[test]
    fn set_items_shuffle_puts_start_first() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![1, 2, 3, 4, 5], 2, &mut rng0());
        assert_valid(&q);
        assert_eq!(q.current(), Some(&3));
        assert_eq!(q.current_index(), Some(2));
        // rng が常に 0: 残り [0,1,3,4] は [1,3,4,0] に混ざる
        assert_eq!(order_values(&q), vec![3, 2, 4, 5, 1]);
    }

    #[test]
    fn set_items_shuffle_uses_rng() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        // 残り [1,2,3,4] に対して rng が 1,2,3 を返す場合
        q.set_items(vec![1, 2, 3, 4, 5], 0, &mut seq_rng(vec![1, 2, 3]));
        assert_valid(&q);
        assert_eq!(order_values(&q), vec![1, 2, 5, 4, 3]);
        assert_eq!(q.current(), Some(&1));
    }

    // ---- 自然送り・先読み ----

    #[test]
    fn advance_auto_off_stops_at_end() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        assert_eq!(q.advance_auto(), Some(&2));
        assert_eq!(q.advance_auto(), Some(&3));
        assert_eq!(q.advance_auto(), None);
        // cursor は末尾のまま
        assert_eq!(q.current(), Some(&3));
        assert_eq!(q.current_index(), Some(2));
        assert_valid(&q);
    }

    #[test]
    fn advance_auto_all_wraps() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        q.set_repeat(RepeatMode::All);
        assert_eq!(q.advance_auto(), Some(&2));
        assert_eq!(q.advance_auto(), Some(&3));
        assert_eq!(q.advance_auto(), Some(&1));
        assert_eq!(q.advance_auto(), Some(&2));
        assert_valid(&q);
    }

    #[test]
    fn advance_auto_all_wraps_without_reshuffling() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        // order = [0,2,1] → [1,3,2]
        q.set_repeat(RepeatMode::All);
        assert_eq!(q.advance_auto(), Some(&3));
        assert_eq!(q.advance_auto(), Some(&2));
        assert_eq!(q.advance_auto(), Some(&1));
        // 並びはそのまま
        assert_eq!(order_values(&q), vec![1, 3, 2]);
        assert_valid(&q);
    }

    #[test]
    fn advance_auto_one_repeats_current() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 1, &mut rng0());
        q.set_repeat(RepeatMode::One);
        assert_eq!(q.advance_auto(), Some(&2));
        assert_eq!(q.advance_auto(), Some(&2));
        assert_eq!(q.current_index(), Some(1));
        assert_eq!(q.peek_auto(), Some(&2));
        assert_valid(&q);
    }

    #[test]
    fn peek_auto_does_not_change_state() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        assert_eq!(q.peek_auto(), Some(&2));
        assert_eq!(q.current(), Some(&1));
        assert_eq!(q.current_index(), Some(0));
        assert_eq!(q.peek_auto(), Some(&2));
        assert_eq!(q.advance_auto(), Some(&2));
        assert_eq!(q.peek_auto(), Some(&3));
        q.advance_auto();
        // 末尾・Off では None（今の曲は変わらない）
        assert_eq!(q.peek_auto(), None);
        assert_eq!(q.current(), Some(&3));
    }

    // ---- 次へ ----

    #[test]
    fn next_manual_ignores_one_repeat() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        q.set_repeat(RepeatMode::One);
        assert_eq!(q.next_manual(), Some(&2));
        assert_eq!(q.next_manual(), Some(&3));
        assert_valid(&q);
    }

    #[test]
    fn next_manual_at_end() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 2, &mut rng0());
        assert_eq!(q.next_manual(), None);
        // Off: 状態は変えない
        assert_eq!(q.current(), Some(&3));
        assert_eq!(q.current_index(), Some(2));

        q.set_repeat(RepeatMode::One);
        assert_eq!(q.next_manual(), None);
        assert_eq!(q.current(), Some(&3));

        q.set_repeat(RepeatMode::All);
        assert_eq!(q.next_manual(), Some(&1));
        assert_eq!(q.current_index(), Some(0));
        assert_valid(&q);
    }

    // ---- 前へ ----

    #[test]
    fn prev_restarts_after_3s() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 1, &mut rng0());
        // 3 秒を「超えて」いれば頭から
        assert_eq!(
            q.prev(Duration::from_millis(3001)),
            PrevAction::RestartCurrent
        );
        assert_eq!(q.current(), Some(&2));
        assert_eq!(q.current_index(), Some(1));
        assert_eq!(q.prev(Duration::from_secs(30)), PrevAction::RestartCurrent);
        assert_eq!(q.current(), Some(&2));
        assert_valid(&q);
    }

    #[test]
    fn prev_moves_at_3s_or_less() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 1, &mut rng0());
        // ちょうど 3 秒は「超えていない」ので移動する
        assert_eq!(q.prev(Duration::from_millis(3000)), PrevAction::Moved);
        assert_eq!(q.current(), Some(&1));
        assert_eq!(q.current_index(), Some(0));
        // 先頭に着いたら、それ以上は戻らない
        assert_eq!(q.prev(Duration::ZERO), PrevAction::RestartCurrent);
        assert_eq!(q.current(), Some(&1));
        assert_valid(&q);
    }

    #[test]
    fn prev_at_first_track() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        // 先頭・Off では頭から
        assert_eq!(q.prev(Duration::ZERO), PrevAction::RestartCurrent);
        assert_eq!(q.current(), Some(&1));
        // One も折り返さない
        q.set_repeat(RepeatMode::One);
        assert_eq!(q.prev(Duration::ZERO), PrevAction::RestartCurrent);
        assert_eq!(q.current(), Some(&1));
        // All なら末尾へ
        q.set_repeat(RepeatMode::All);
        assert_eq!(q.prev(Duration::ZERO), PrevAction::Moved);
        assert_eq!(q.current(), Some(&3));
        assert_eq!(q.current_index(), Some(2));
        assert_valid(&q);
    }

    // ---- 飛ぶ・追加 ----

    #[test]
    fn jump_to_sets_current_by_item_index() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3, 4], 0, &mut rng0());
        assert_eq!(q.jump_to(3), Some(&4));
        assert_eq!(q.current_index(), Some(3));
        // 範囲外は変えない
        assert_eq!(q.jump_to(99), None);
        assert_eq!(q.current(), Some(&4));
        assert_valid(&q);
    }

    #[test]
    fn jump_to_works_while_shuffling() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![1, 2, 3, 4], 0, &mut rng0());
        // order = [0,2,3,1] → [1,3,4,2]
        assert_eq!(order_values(&q), vec![1, 3, 4, 2]);
        assert_eq!(q.jump_to(2), Some(&3));
        assert_eq!(q.current_index(), Some(2));
        // 再生順は変わらない
        assert_eq!(order_values(&q), vec![1, 3, 4, 2]);
        assert_valid(&q);
    }

    #[test]
    fn push_back_appends_to_end() {
        let mut q = PlayQueue::new();
        q.push_back(1);
        // 空からの追加で先頭が今の曲になる
        assert_eq!(q.current(), Some(&1));
        assert_eq!(q.len(), 1);
        assert_valid(&q);

        q.push_back(2);
        assert_eq!(item_values(&q), vec![1, 2]);
        assert_eq!(order_values(&q), vec![1, 2]);
        // 今の曲は変わらない
        assert_eq!(q.current(), Some(&1));
        assert_valid(&q);
    }

    #[test]
    fn push_back_while_shuffling_goes_to_play_order_end() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        // order = [0,2,1] → [1,3,2]
        q.push_back(4);
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![1, 2, 3, 4]);
        assert_eq!(order_values(&q), vec![1, 3, 2, 4]);
        assert_eq!(q.current(), Some(&1));
    }

    #[test]
    fn play_next_inserts_after_current() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 1, &mut rng0());
        q.play_next(9);
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![1, 2, 9, 3]);
        assert_eq!(order_values(&q), vec![1, 2, 9, 3]);
        assert_eq!(q.current(), Some(&2));
        assert_eq!(q.current_index(), Some(1));
    }

    #[test]
    fn play_next_inserts_after_current_while_shuffling() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![1, 2, 3], 1, &mut rng0());
        // order = [1,2,0] → [2,3,1]、今の曲は 2（items 添字 1）
        assert_eq!(order_values(&q), vec![2, 3, 1]);
        q.play_next(9);
        assert_valid(&q);
        // items でも order でも 2 の直後
        assert_eq!(item_values(&q), vec![1, 2, 9, 3]);
        assert_eq!(order_values(&q), vec![2, 9, 3, 1]);
        assert_eq!(q.current(), Some(&2));
        assert_eq!(q.current_index(), Some(1));
    }

    #[test]
    fn play_next_on_empty_behaves_like_push_back() {
        let mut q = PlayQueue::new();
        q.play_next(5);
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![5]);
        assert_eq!(q.current(), Some(&5));
    }

    // ---- 削除 ----

    #[test]
    fn remove_non_current_keeps_current() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![1, 2, 3, 4], 1, &mut rng0());
        // order = [1,2,3,0] → [2,3,4,1]、今の曲は 2
        assert_eq!(order_values(&q), vec![2, 3, 4, 1]);
        assert!(!q.remove(0));
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![2, 3, 4]);
        assert_eq!(order_values(&q), vec![2, 3, 4]);
        assert_eq!(q.current(), Some(&2));
        assert_eq!(q.current_index(), Some(0));
    }

    #[test]
    fn remove_current_takes_next() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![1, 2, 3, 4], 1, &mut rng0());
        // order = [1,2,3,0] → [2,3,4,1]、今の曲は 2（order の先頭）
        assert!(q.remove(1));
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![1, 3, 4]);
        assert_eq!(order_values(&q), vec![3, 4, 1]);
        assert_eq!(q.current(), Some(&3));
    }

    #[test]
    fn remove_current_at_play_order_end_takes_prev() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        // order = [0,2,1] → [1,3,2]。末尾の 2（items 添字 1）を今の曲にする
        assert_eq!(q.jump_to(1), Some(&2));
        assert!(q.remove(1));
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![1, 3]);
        assert_eq!(order_values(&q), vec![1, 3]);
        assert_eq!(q.current(), Some(&3));
    }

    #[test]
    fn remove_last_item_clears_current() {
        let mut q = PlayQueue::new();
        q.push_back(1);
        assert!(q.remove(0));
        assert!(q.is_empty());
        assert_eq!(q.current(), None);
        assert_eq!(q.current_index(), None);
        assert_valid(&q);
        // 範囲外は no-op
        assert!(!q.remove(0));
        assert_valid(&q);
    }

    // ---- 並べ替え ----

    #[test]
    fn move_item_without_shuffle_follows_display_order() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3, 4], 2, &mut rng0());
        // 今の曲は 3
        q.move_item(0, 2);
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![2, 3, 1, 4]);
        assert_eq!(order_values(&q), vec![2, 3, 1, 4]);
        assert_eq!(q.current(), Some(&3));
        assert_eq!(q.current_index(), Some(1));
    }

    #[test]
    fn move_item_with_shuffle_keeps_play_sequence() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        // order = [0,2,1] → [1,3,2]
        assert_eq!(order_values(&q), vec![1, 3, 2]);
        q.move_item(0, 2);
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![2, 3, 1]);
        // 再生順の曲の並びは変わらない
        assert_eq!(order_values(&q), vec![1, 3, 2]);
        assert_eq!(q.current(), Some(&1));
        assert_eq!(q.current_index(), Some(2));
    }

    #[test]
    fn move_item_out_of_range_is_noop() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        q.move_item(0, 99);
        q.move_item(99, 0);
        q.move_item(3, 1);
        assert_valid(&q);
        assert_eq!(item_values(&q), vec![1, 2, 3]);
        assert_eq!(q.current(), Some(&1));
    }

    // ---- シャッフル ----

    #[test]
    fn set_shuffle_on_puts_current_first() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3, 4], 2, &mut rng0());
        // 今の曲は 3
        q.set_shuffle(true, &mut rng0());
        assert_valid(&q);
        assert!(q.shuffle());
        assert_eq!(q.current(), Some(&3));
        assert_eq!(q.current_index(), Some(2));
        // 残り [0,1,3] は rng0 で [1,3,0] に混ざる
        assert_eq!(order_values(&q), vec![3, 2, 4, 1]);
    }

    #[test]
    fn set_shuffle_off_returns_to_display_order() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3, 4], 2, &mut rng0());
        q.set_shuffle(true, &mut rng0());
        q.set_shuffle(false, &mut rng0());
        assert_valid(&q);
        assert!(!q.shuffle());
        assert_eq!(item_values(&q), vec![1, 2, 3, 4]);
        assert_eq!(order_values(&q), vec![1, 2, 3, 4]);
        // 今の曲の位置から続ける
        assert_eq!(q.current(), Some(&3));
        assert_eq!(q.current_index(), Some(2));
    }

    #[test]
    fn set_shuffle_toggle_keeps_current() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3, 4, 5], 3, &mut rng0());
        let before = q.current().copied();
        for _ in 0..3 {
            q.set_shuffle(true, &mut rng0());
            assert_eq!(q.current().copied(), before);
            q.set_shuffle(false, &mut rng0());
            assert_eq!(q.current().copied(), before);
            assert_eq!(order_values(&q), vec![1, 2, 3, 4, 5]);
            assert_valid(&q);
        }
    }

    #[test]
    fn set_shuffle_same_value_is_noop() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 0, &mut rng0());
        // すでにオフ → 何もしない
        let snap = order_values(&q);
        q.set_shuffle(false, &mut rng0());
        assert_eq!(order_values(&q), snap);

        q.set_shuffle(true, &mut rng0());
        let snap = order_values(&q);
        // すでにオン → 混ぜ直さない
        q.set_shuffle(true, &mut rng0());
        assert_eq!(order_values(&q), snap);
        assert_valid(&q);
    }

    // ---- リピート設定 ----

    #[test]
    fn repeat_setters() {
        let mut q = PlayQueue::<u32>::new();
        assert_eq!(q.repeat(), RepeatMode::Off);
        q.set_repeat(RepeatMode::One);
        assert_eq!(q.repeat(), RepeatMode::One);
        q.set_repeat(RepeatMode::All);
        assert_eq!(q.repeat(), RepeatMode::All);
        q.set_repeat(RepeatMode::Off);
        assert_eq!(q.repeat(), RepeatMode::Off);
    }

    #[test]
    fn clear_keeps_settings() {
        let mut q = PlayQueue::new();
        q.set_items(vec![1, 2, 3], 1, &mut rng0());
        q.set_repeat(RepeatMode::All);
        q.set_shuffle(true, &mut rng0());
        q.clear();
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
        assert!(q.items().is_empty());
        assert!(q.play_order().is_empty());
        assert_eq!(q.current(), None);
        assert_eq!(q.current_index(), None);
        assert_eq!(q.repeat(), RepeatMode::All);
        assert!(q.shuffle());
        assert_valid(&q);
    }

    // ---- 永続化 ----

    #[test]
    fn serde_json_round_trip() {
        let mut q = PlayQueue::new();
        q.set_shuffle(true, &mut rng0());
        q.set_items(vec![10, 20, 30], 1, &mut rng0());
        q.set_repeat(RepeatMode::All);
        q.push_back(40);
        q.play_next(50);
        assert_valid(&q);

        let json = serde_json::to_string(&q).expect("JSON に変換できる");
        let back: PlayQueue<u32> = serde_json::from_str(&json).expect("JSON から戻せる");
        assert_eq!(q, back);
        assert_eq!(q.current(), back.current());
        assert_eq!(item_values(&q), item_values(&back));
        assert_eq!(order_values(&q), order_values(&back));
    }

    #[test]
    fn serde_json_round_trip_empty() {
        let q = PlayQueue::<u32>::new();
        let json = serde_json::to_string(&q).expect("JSON に変換できる");
        let back: PlayQueue<u32> = serde_json::from_str(&json).expect("JSON から戻せる");
        assert_eq!(q, back);
    }
}
