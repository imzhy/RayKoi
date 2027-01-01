use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::watch;

const MAX_WORKERS: usize = 4;

#[derive(Clone, Copy)]
pub(super) enum Target {
    All,
    Node(Id),
    Group(Id),
}

fn test_jobs(db: &Catalog, visible: &[usize], target: Target) -> Vec<(Id, String)> {
    visible
        .iter()
        .map(|&i| &db.nodes[i])
        .filter(|n| match target {
            Target::All => true,
            Target::Node(id) => n.id == id,
            Target::Group(id) => n.group() == id,
        })
        .map(|n| (n.id, n.link.clone()))
        .collect()
}

enum Update {
    Started(usize),
    Measured(usize, Kind, Option<u64>),
}

pub(super) struct RunningTest {
    pub(super) cancel: watch::Sender<bool>,
    jobs: Arc<[(Id, String)]>,
    // Queued jobs have no active metric. Completed jobs leave the map in any order.
    pending: HashMap<Id, Option<Kind>>,
}

impl RunningTest {
    fn new(jobs: Arc<[(Id, String)]>, cancel: watch::Sender<bool>) -> Self {
        let pending = jobs.iter().map(|(id, _)| (*id, None)).collect();
        Self {
            cancel,
            jobs,
            pending,
        }
    }

    pub(super) fn total(&self) -> usize {
        self.jobs.len()
    }

    pub(super) fn done(&self) -> usize {
        self.total() - self.pending.len()
    }

    pub(super) fn measuring(&self, id: Id, kind: Kind) -> bool {
        self.pending.get(&id) == Some(&Some(kind)) && !*self.cancel.borrow()
    }

    fn advance(&mut self, index: usize, next: Option<Kind>) {
        let id = self.jobs[index].0;
        if let Some(kind) = next {
            self.pending.insert(id, Some(kind));
        } else {
            self.pending.remove(&id);
        }
    }

    // A subscription refresh or manual edit can invalidate the worker's snapshot.
    pub(super) fn cancel_if_stale(&self, db: &Catalog) {
        let links: HashMap<_, _> = db.nodes.iter().map(|n| (n.id, &n.link)).collect();
        if self
            .jobs
            .iter()
            .any(|(id, link)| self.pending.contains_key(id) && links.get(id).copied() != Some(link))
        {
            self.cancel.send_replace(true);
        }
    }
}

// Each worker owns a node's core until all its measurements finish, then takes
// the next unclaimed node. A slow node never holds up another worker's queue.
fn start_workers(
    count: usize,
    cancel: watch::Receiver<bool>,
    check: impl Fn(usize, &mut watch::Receiver<bool>) + Send + Sync + 'static,
) -> std::io::Result<()> {
    let next = Arc::new(AtomicUsize::new(0));
    let check = Arc::new(check);
    for i in 0..count.min(MAX_WORKERS) {
        let next = next.clone();
        let check = check.clone();
        let mut cancel = cancel.clone();
        let worker = thread::Builder::new()
            .name(format!("node-check-{i}"))
            .spawn(move || {
                while !*cancel.borrow() && cancel.has_changed().is_ok() {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= count {
                        break;
                    }
                    check(index, &mut cancel);
                }
            });
        if let Err(error) = worker {
            // Already started workers can still drain the queue.
            if i == 0 {
                return Err(error);
            }
            break;
        }
    }
    Ok(())
}

impl Dashboard {
    pub(super) fn test(&mut self, target: Target, cx: &mut Context<Self>) {
        if self.extra.testing.is_some() {
            return;
        }
        if self.tun_enabled() {
            self.fail(tr(
                "请先关闭 TUN。",
                "Turn off TUN first.",
                "先に TUN をオフにしてください。",
                "먼저 TUN을 끄세요.",
            ));
            return;
        }
        let jobs = test_jobs(&self.store.data, &self.extra.nodes.matches, target);
        if jobs.is_empty() {
            self.fail(tr(
                "筛选结果中没有待测节点",
                "No matching nodes. Check the current filter.",
                "テスト対象のノードがありません。絞り込み条件を確認してください。",
                "테스트할 노드가 없습니다. 필터를 확인하세요.",
            ));
            return;
        }
        self.pending_delete = None;
        let (cancel, worker_cancel) = watch::channel(false);
        let jobs: Arc<[_]> = jobs.into();
        let targets = jobs.clone();
        let (tx, rx) = async_channel::bounded(MAX_WORKERS * 2);
        let workers = start_workers(jobs.len(), worker_cancel, move |index, cancel| {
            if tx.send_blocking(Update::Started(index)).is_err() || *cancel.borrow() {
                return;
            }
            let mut session = probe::Session::open(&targets[index].1).ok();
            for kind in [Kind::Latency, Kind::Download] {
                if *cancel.borrow() || tx.is_closed() {
                    return;
                }
                let result = session.as_mut().and_then(|s| s.check(kind, cancel).ok());
                if *cancel.borrow()
                    || tx
                        .send_blocking(Update::Measured(index, kind, result))
                        .is_err()
                {
                    return;
                }
            }
        });
        if workers.is_err() {
            self.fail(tr(
                "无法启动测速",
                "Could not start checks.",
                "速度テストを開始できません。",
                "속도 테스트를 시작할 수 없습니다.",
            ));
            return;
        }
        self.extra.testing = Some(RunningTest::new(jobs, cancel));
        self.notice(tr(
            "正在测试连接…",
            "Testing connections…",
            "接続をテスト中…",
            "연결 테스트 중…",
        ));
        cx.spawn(async move |this, cx| {
            let mut passed = false;
            while let Ok(update) = rx.recv().await {
                if this
                    .update(cx, |v, cx| {
                        let Some(run) = &mut v.extra.testing else { return };
                        match update {
                            Update::Started(index) => run.advance(index, Some(Kind::Latency)),
                            Update::Measured(index, kind, result) => {
                                let next = (kind == Kind::Latency).then_some(Kind::Download);
                                run.advance(index, next);
                                let (id, link) = &run.jobs[index];
                                if v.store.data.nodes.iter().any(|n| n.id == *id && &n.link == link) {
                                    v.extra.scores.entry(*id).or_default().record(kind, result);
                                    passed |= result.is_some();
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |v, cx| {
                let Some(run) = v.extra.testing.take() else { return };
                v.reindex();
                if *run.cancel.borrow() {
                    v.notice(tr(
                        "已取消测速",
                        "Checks canceled.",
                        "速度テストをキャンセルしました。",
                        "속도 테스트를 취소했습니다.",
                    ));
                } else if passed {
                    v.notice(tr(
                        "测试完成，请在节点列表查看结果。",
                        "Checks finished. See results in Nodes.",
                        "テストが完了しました。ノード一覧で結果を確認できます。",
                        "테스트를 마쳤습니다. 노드 목록에서 결과를 확인하세요.",
                    ));
                } else {
                    v.fail(tr(
                        "无可用测试结果，请检查节点或测试服务",
                        "No successful checks. Verify nodes or test service.",
                        "すべてのテストに失敗しました。ノードまたはテストサービスを確認してください。",
                        "테스트에 모두 실패했습니다. 노드 또는 테스트 서비스를 확인하세요.",
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, Kind, MAX_WORKERS, RunningTest, Target, start_workers, test_jobs, watch};

    #[test]
    fn network_tests_use_the_filtered_order_or_the_requested_row() {
        let mut db = Catalog::default();
        db.manual(
            (1..=14)
                .map(|i| format!("trojan://test@node-{i}.example:443"))
                .collect(),
        );
        let visible: Vec<_> = (1..14).rev().collect();
        let target = db.nodes[11].id;
        let jobs = test_jobs(&db, &visible, Target::All);
        assert_eq!(jobs.len(), 13);
        assert_eq!(jobs[0].0, db.nodes[13].id);
        assert_eq!(jobs[12].0, db.nodes[1].id);
        assert_eq!(
            test_jobs(&db, &visible, Target::Node(target)),
            vec![jobs[2].clone()]
        );
        assert!(test_jobs(&db, &[0], Target::Node(target)).is_empty());
        db.replace_feed("https://feed.example".into(), vec!["a".into(), "b".into()])
            .unwrap();
        let feed = db.feeds[0].id;
        let group = test_jobs(&db, &[15, 0, 14], Target::Group(feed));
        assert_eq!(
            group,
            [(db.nodes[15].id, "b".into()), (db.nodes[14].id, "a".into())]
        );
        assert_eq!(test_jobs(&db, &[14, 1], Target::Group(feed)), group[1..]);
    }

    #[test]
    fn interleaved_results_only_finish_their_own_node() {
        let mut db = Catalog::default();
        db.manual(vec!["first".into(), "second".into(), "third".into()]);
        let (cancel, rx) = watch::channel(false);
        let mut run = RunningTest::new(test_jobs(&db, &[0, 1, 2], Target::All).into(), cancel);
        let (a, b) = (db.nodes[0].id, db.nodes[1].id);
        run.advance(0, Some(Kind::Latency));
        run.advance(1, Some(Kind::Latency));
        run.advance(1, Some(Kind::Download));
        assert!(run.measuring(a, Kind::Latency));
        assert!(run.measuring(b, Kind::Download));
        assert_eq!(run.done(), 0);
        run.advance(1, None);
        assert_eq!(run.done(), 1);
        assert!(!run.measuring(b, Kind::Download));
        db.remove(b);
        run.cancel_if_stale(&db);
        assert!(!*rx.borrow());
        db.nodes[0].link = "changed".into();
        run.cancel_if_stale(&db);
        assert!(*rx.borrow());
        assert!(!run.measuring(a, Kind::Latency));
    }

    #[test]
    fn workers_are_bounded_and_share_jobs_without_duplicates() {
        use std::{collections::HashSet, sync::mpsc, thread, time::Duration};
        let (_cancel, rx) = watch::channel(false);
        let (tx, events) = mpsc::channel();
        let (release, gate) = async_channel::bounded::<()>(1);
        let count = MAX_WORKERS * 3 + 1;
        start_workers(count, rx, move |index, _| {
            tx.send((index, thread::current().id())).unwrap();
            if index < MAX_WORKERS {
                let _ = gate.recv_blocking();
            }
        })
        .unwrap();
        let mut jobs = Vec::new();
        let mut threads = HashSet::new();
        for _ in 0..MAX_WORKERS {
            let (index, thread) = events.recv_timeout(Duration::from_secs(3)).unwrap();
            jobs.push(index);
            threads.insert(thread);
        }
        assert_eq!(threads.len(), MAX_WORKERS);
        release.close();
        for (index, thread) in events {
            assert!(threads.contains(&thread));
            jobs.push(index);
        }
        jobs.sort_unstable();
        assert_eq!(jobs, (0..count).collect::<Vec<_>>());
    }

    #[test]
    fn cancellation_stops_all_workers_before_the_next_job() {
        use std::{sync::mpsc, time::Duration};
        let (cancel, rx) = watch::channel(false);
        let (tx, events) = mpsc::channel();
        let (release, gate) = async_channel::bounded::<()>(1);
        start_workers(MAX_WORKERS + 5, rx, move |index, _| {
            tx.send(index).unwrap();
            let _ = gate.recv_blocking();
        })
        .unwrap();
        for _ in 0..MAX_WORKERS {
            events.recv_timeout(Duration::from_secs(3)).unwrap();
        }
        cancel.send_replace(true);
        release.close();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
