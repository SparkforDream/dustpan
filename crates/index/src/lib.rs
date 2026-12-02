//! 硬链接记账与共享组。
//!
//! 这一层解决一个看起来简单、算错了会非常离谱的问题：**同一批字节有多个名字时，
//! 删掉几个才算真的腾出空间？**
//!
//! 答案：只有当这个 inode 的**全部名字**都被删掉时，字节才释放。
//! Windows 没有 APFS clone，只有硬链接；而 uv 把包文件硬链接进 `.venv`、
//! pnpm 把包文件硬链接进 `node_modules`。
//!
//! 本机实测（Chrome 目录之外）：
//!
//! ```text
//! uv cache 目录 3343 MB，只删它实际腾出 1973 MB —— 798 MB 被 .venv 持有
//! pnpm store 目录 116 MB，只删它实际腾出 39 MB —— 77 MB 被 node_modules 持有
//! ```
//!
//! 按文件夹统计的工具在这里必然虚高。所以需要三件事：
//!
//! 1. **按 inode 分组**，知道哪些 item 持有它
//! 2. **单删只算 own**，被别处持有的部分进 `trapped`
//! 3. **整组删才算 shared**，因为引用全被覆盖了
//!
//! 第 3 点还带出一个产品决策：如果「整组删」比「分开删」多腾出的字节够多，
//! 就该把它作为一个组合项呈现出来，而不是让人一个个点、点完发现没省空间。

use std::collections::{HashMap, HashSet};

use agentsweep_fs::FileInfo;

/// 一起删掉一批 item 之后，字节的去向。
///
/// 三者之和等于这批 item 触及的全部 inode 占用。之所以要分三类，
/// 是因为"删了"和"腾出来了"不是一回事——用户看到的数字必须是后者。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Freed {
    /// 独占字节：这些 inode 只有本 item 持有，删了就释放。
    pub own: u64,
    /// 共享字节：引用全被这批 item 覆盖，真正释放。
    pub shared: u64,
    /// 滞留字节：还有别处持有，删了也腾不出来。
    pub trapped: u64,
}

impl Freed {
    /// 实际能腾出的字节。
    #[must_use]
    pub fn total(self) -> u64 {
        self.own + self.shared
    }

    /// 合并两个结果。
    #[must_use]
    pub fn merge(self, other: Self) -> Self {
        Self {
            own: self.own + other.own,
            shared: self.shared + other.shared,
            trapped: self.trapped + other.trapped,
        }
    }
}

/// 一个 inode 的状态。
#[derive(Debug, Clone)]
struct Inode {
    /// 实际占用的磁盘字节（不是逻辑大小——稀疏文件两者差很多）。
    alloc: u64,
    /// 磁盘上的名字总数。来自 `nNumberOfLinks`。
    refs: u64,
    /// 每个 item 持有这个 inode 的**名字个数**。
    ///
    /// **这里存的必须是名字个数，不是"哪些 item 持有它"。**
    /// 一个 inode 可能被同一个 item 持有多个名字——uv cache 内部就有这种
    /// 自链接，本机实测有 61.5 MB 是这样。如果只记"谁持有"，
    /// 单删这个 item 时会被误判成"还有人持有"而算进 trapped。
    ///
    /// 用 BTreeMap 保证顺序确定，否则同一批数据在不同运行里会产出不同文案。
    names: std::collections::BTreeMap<String, u64>,
}

/// 硬链接账本。
///
/// 用法：先对每个待处置项 `register` 它的文件列表，再问 `freed`。
#[derive(Debug, Default)]
pub struct SharedLedger {
    inodes: HashMap<(u64, u64), Inode>,
    /// item id → 它持有哪些 inode。反查用，避免遍历全部 inode。
    item_inodes: HashMap<String, HashSet<(u64, u64)>>,
}

impl SharedLedger {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一个 item 占有的文件。
    ///
    /// **重复调用是幂等的**：同一个 item 再登记一次会先清空旧登记。
    /// 但一次调用里同一个 inode 出现两次会计两次名字——那是真的两个硬链接名，
    /// 不是重复登记。
    pub fn register(&mut self, item_id: &str, files: &[FileInfo]) {
        // 清掉旧登记，让重复调用幂等
        if let Some(old) = self.item_inodes.remove(item_id) {
            for key in old {
                if let Some(node) = self.inodes.get_mut(&key) {
                    node.names.remove(item_id);
                }
            }
            self.inodes.retain(|_, n| !n.names.is_empty());
        }

        // 先在本批内数清楚每个 inode 有几个名字
        let mut counts: HashMap<(u64, u64), (u64, u64)> = HashMap::new();
        for f in files {
            let e = counts.entry(f.key()).or_insert((f.alloc, 0));
            e.1 += 1;
        }

        let mut keys: HashSet<(u64, u64)> = HashSet::new();
        for (key, (alloc, count)) in counts {
            keys.insert(key);
            let node = self.inodes.entry(key).or_insert_with(|| Inode {
                alloc,
                // nlink 为 0 说明拿不到真实名字数（老实现的老毛病），
                // 按 1 处理，否则所有文件都会算成"共享"
                refs: files
                    .iter()
                    .find(|f| f.key() == key)
                    .map_or(1, |f| f.links.max(1)),
                names: std::collections::BTreeMap::new(),
            });
            node.names.insert(item_id.to_string(), count);
        }
        if !keys.is_empty() {
            self.item_inodes.insert(item_id.to_string(), keys);
        }
    }

    /// 这些 item 一起删掉，各能腾出多少。
    ///
    /// 判据是「这批 item 覆盖了这个 inode 的多少个名字」：
    ///
    /// - `refs <= 1`：只有这一个名字，删了就释放 → `own`
    /// - 覆盖的名字数 >= `refs`：所有名字都在本批里 → `shared`
    /// - 否则：还有别处持有 → `trapped`
    ///
    /// 「覆盖的名字数」而不是「持有它的 item 数」——同一个 item 可能持有
    /// 一个 inode 的多个名字（uv cache 内部自链接），按 item 数会少算。
    #[must_use]
    pub fn freed(&self, item_ids: &HashSet<&str>) -> Freed {
        let mut out = Freed::default();
        let mut seen: HashSet<&(u64, u64)> = HashSet::new();

        for id in item_ids {
            let Some(keys) = self.item_inodes.get(*id) else {
                continue;
            };
            for key in keys {
                if !seen.insert(key) {
                    continue; // 已经被别的 item 处理过
                }
                let Some(node) = self.inodes.get(key) else {
                    continue;
                };
                // 这个 inode 有多少个名字落在本批 item 里
                let held: u64 = node
                    .names
                    .iter()
                    .filter(|(h, _)| item_ids.contains(h.as_str()))
                    .map(|(_, n)| *n)
                    .sum();
                if held == 0 {
                    continue;
                }
                if node.refs <= 1 {
                    out.own += node.alloc;
                } else if held >= node.refs {
                    out.shared += node.alloc;
                } else {
                    out.trapped += node.alloc;
                }
            }
        }
        out
    }

    /// 单个 item 删掉能腾出多少。被共享的部分会进 `trapped`。
    #[must_use]
    pub fn freed_single(&self, item_id: &str) -> Freed {
        self.freed(&HashSet::from([item_id]))
    }

    /// 这个 item 有没有任何被共享（`refs > 1`）的文件。
    #[must_use]
    pub fn has_sharing(&self, item_id: &str) -> bool {
        self.item_inodes
            .get(item_id)
            .is_some_and(|keys| keys.iter().any(|k| self.inodes.get(k).is_some_and(|n| n.refs > 1)))
    }

    /// 把「互相持有同一个 inode 的 item」并成组。
    ///
    /// 这是组合记账的前提：只删组里的一部分，被共享的字节一个都释放不出来；
    /// 整组一起删才会。用并查集做连通分量——一个 inode 只要被两个以上 item
    /// 持有，就把这些 item 连起来。
    ///
    /// 返回的每个组至少两个成员，且组内确实存在跨 item 的共享。
    /// 组之间按成员数量降序、再按首个成员 id 升序排列，保证输出确定。
    #[must_use]
    pub fn shared_groups(&self) -> Vec<Vec<String>> {
        let ids: Vec<&String> = self.item_inodes.keys().collect();
        let index: HashMap<&str, usize> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();

        let mut parent: Vec<usize> = (0..ids.len()).collect();

        fn find(parent: &mut [usize], mut x: usize) -> usize {
            while parent[x] != x {
                parent[x] = parent[parent[x]];
                x = parent[x];
            }
            x
        }

        for node in self.inodes.values() {
            if node.refs <= 1 || node.names.len() < 2 {
                continue;
            }
            let mut iter = node.names.keys().filter_map(|h| index.get(h.as_str()).copied());
            let Some(first) = iter.next() else { continue };
            let ra = find(&mut parent, first);
            for other in iter {
                let rb = find(&mut parent, other);
                if ra != rb {
                    parent[rb] = ra;
                }
            }
        }

        let mut buckets: HashMap<usize, Vec<String>> = HashMap::new();
        for (i, id) in ids.iter().enumerate() {
            let root = find(&mut parent, i);
            buckets.entry(root).or_default().push((*id).clone());
        }

        let mut groups: Vec<Vec<String>> = buckets
            .into_values()
            .filter(|g| g.len() >= 2)
            .map(|mut g| {
                g.sort();
                g
            })
            .collect();
        groups.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a[0].cmp(&b[0])));
        groups
    }

    /// 账本里有多少个不同的 inode。
    #[must_use]
    pub fn inode_count(&self) -> usize {
        self.inodes.len()
    }

    /// 有多少个 inode 是跨 item 共享的。
    #[must_use]
    pub fn shared_inode_count(&self) -> usize {
        self.inodes
            .values()
            .filter(|n| n.refs > 1 && n.names.len() > 1)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(volume: u64, index: u64, links: u64, alloc: u64) -> FileInfo {
        FileInfo {
            path: String::new(),
            volume,
            index,
            links,
            alloc,
            logical: alloc,
            mtime: 0.0,
        }
    }

    fn ids<'a>(list: &[&'a str]) -> HashSet<&'a str> {
        list.iter().copied().collect()
    }

    #[test]
    fn exclusive_files_count_as_own() {
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 1, 5000)]);
        let f = l.freed_single("a");
        assert_eq!(f.own, 5000);
        assert_eq!(f.shared, 0);
        assert_eq!(f.trapped, 0);
        assert_eq!(f.total(), 5000);
    }

    #[test]
    fn shared_file_is_trapped_when_one_deleted() {
        let mut l = SharedLedger::new();
        // 同一个 inode，两个名字（nlink=2），分别被 a 和 b 持有
        l.register("a", &[file(1, 100, 2, 5000)]);
        l.register("b", &[file(1, 100, 2, 5000)]);

        let fa = l.freed_single("a");
        assert_eq!(fa.own, 0, "没有独占文件");
        assert_eq!(fa.trapped, 5000, "另一个持有者还在，腾不出来");
        assert_eq!(fa.total(), 0, "单删 a 一个字节都腾不出来");
    }

    #[test]
    fn shared_file_freed_when_whole_group_deleted() {
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 2, 5000)]);
        l.register("b", &[file(1, 100, 2, 5000)]);

        let both = l.freed(&ids(&["a", "b"]));
        assert_eq!(both.shared, 5000, "两个都删，共享部分才释放");
        assert_eq!(both.trapped, 0);
        assert_eq!(both.total(), 5000);
    }

    #[test]
    fn group_frees_more_than_parts() {
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 2, 5000), file(1, 200, 1, 1000)]);
        l.register("b", &[file(1, 100, 2, 5000), file(1, 300, 1, 2000)]);

        let apart = l.freed_single("a").total() + l.freed_single("b").total();
        let together = l.freed(&ids(&["a", "b"])).total();
        assert_eq!(apart, 3000, "分开删只有各自独占的部分");
        assert_eq!(together, 8000, "一起删连共享部分也拿到");
        assert!(together > apart);
    }

    #[test]
    fn has_sharing_detects_links() {
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 1, 100)]);
        l.register("b", &[file(1, 200, 2, 100)]);
        assert!(!l.has_sharing("a"));
        assert!(l.has_sharing("b"));
    }

    #[test]
    fn zero_links_treated_as_single() {
        // 拿不到 nlink 时按 1 处理，否则所有文件都会被当成共享
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 0, 5000)]);
        let f = l.freed_single("a");
        assert_eq!(f.own, 5000);
        assert_eq!(f.trapped, 0);
    }

    #[test]
    fn groups_pair_two_items() {
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 2, 500)]);
        l.register("b", &[file(1, 100, 2, 500)]);
        let groups = l.shared_groups();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0], vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn groups_merge_three_items() {
        let mut l = SharedLedger::new();
        for id in ["a", "b", "c"] {
            l.register(id, &[file(1, 100, 3, 500)]);
        }
        let groups = l.shared_groups();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 3);
    }

    #[test]
    fn independent_item_stays_out_of_group() {
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 2, 500)]);
        l.register("b", &[file(1, 100, 2, 500)]);
        l.register("c", &[file(1, 999, 1, 500)]); // 完全独立
        let groups = l.shared_groups();
        assert_eq!(groups.len(), 1);
        assert!(!groups[0].contains(&"c".to_string()));
    }

    #[test]
    fn chain_sharing_forms_one_group() {
        // a 和 b 共享 inode1，b 和 c 共享 inode2 → 三者应当在同一组
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 2, 100)]);
        l.register("b", &[file(1, 100, 2, 100), file(1, 200, 2, 100)]);
        l.register("c", &[file(1, 200, 2, 100)]);
        let groups = l.shared_groups();
        assert_eq!(groups.len(), 1, "传递性共享应当合并成一组");
        assert_eq!(groups[0].len(), 3);
    }

    #[test]
    fn no_groups_without_sharing() {
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 1, 100)]);
        l.register("b", &[file(1, 200, 1, 100)]);
        assert!(l.shared_groups().is_empty());
    }

    #[test]
    fn duplicate_registration_does_not_double_count() {
        let mut l = SharedLedger::new();
        let f = file(1, 100, 1, 5000);
        l.register("a", std::slice::from_ref(&f));
        l.register("a", &[f]); // 同一 item 再登记一次
        let freed = l.freed_single("a");
        assert_eq!(freed.own, 5000, "重复登记不能把字节算两遍");
        assert_eq!(l.inode_count(), 1);
    }

    #[test]
    fn freed_merges_and_sums() {
        let a = Freed { own: 1, shared: 2, trapped: 3 };
        let b = Freed { own: 10, shared: 20, trapped: 30 };
        let m = a.merge(b);
        assert_eq!(m.own, 11);
        assert_eq!(m.shared, 22);
        assert_eq!(m.trapped, 33);
        assert_eq!(m.total(), 33);
    }

    #[test]
    fn unknown_item_yields_zero() {
        let l = SharedLedger::new();
        let f = l.freed_single("nope");
        assert_eq!(f.total(), 0);
    }

    #[test]
    fn shared_inode_count_only_counts_cross_item() {
        let mut l = SharedLedger::new();
        // inode 100 被 a、b 共享 → 算
        l.register("a", &[file(1, 100, 2, 10), file(1, 200, 1, 10)]);
        l.register("b", &[file(1, 100, 2, 10)]);
        // inode 200 只有 a 一个持有者 → 不算
        assert_eq!(l.shared_inode_count(), 1);
    }

    #[test]
    fn same_item_holding_multiple_names_of_one_inode() {
        // uv cache 内部就有这种自链接：同一个 inode 在同一个目录里有两个名字。
        // 单删这个 item 时两个名字都跟着消失，字节必须算进 total，
        // 不能因为"名字数 > 1"就误判成还有别处持有。
        let mut l = SharedLedger::new();
        l.register("cache", &[file(1, 100, 2, 5000), file(1, 100, 2, 5000)]);
        let freed = l.freed_single("cache");
        assert_eq!(
            freed.total(),
            5000,
            "两个名字都在本 item 里，删了就释放，不能进 trapped"
        );
        assert_eq!(freed.trapped, 0, "不该判成还有别处持有");
        // 归到 shared 而非 own：这个 inode 确实有多个名字，
        // 只是全被本 item 覆盖了。分类不同，total 一致。
        assert_eq!(freed.shared, 5000);
    }

    #[test]
    fn real_uv_pattern_self_link_plus_external_link() {
        // 真实场景：一个 inode 有 3 个名字 —— cache 内部 2 个 + venv 1 个。
        // 只删 cache：覆盖 2/3 → trapped（venv 还在用）
        // 一起删    ：覆盖 3/3 → shared
        let mut l = SharedLedger::new();
        l.register(
            "cache",
            &[file(1, 100, 3, 3000), file(1, 100, 3, 3000)],
        );
        l.register("venv", &[file(1, 100, 3, 3000)]);

        let only_cache = l.freed_single("cache");
        assert_eq!(only_cache.total(), 0, "venv 还持有，一个字节都腾不出");
        assert_eq!(only_cache.trapped, 3000);

        let both = l.freed(&ids(&["cache", "venv"]));
        assert_eq!(both.total(), 3000, "三个名字全覆盖才释放");
        assert_eq!(both.shared, 3000);
        assert_eq!(both.trapped, 0);
    }

    #[test]
    fn re_register_replaces_not_accumulates() {
        let mut l = SharedLedger::new();
        l.register("a", &[file(1, 100, 1, 5000)]);
        l.register("a", &[file(1, 200, 1, 3000)]);
        let freed = l.freed_single("a");
        assert_eq!(freed.own, 3000, "重复登记应当替换上一次");
        assert_eq!(l.inode_count(), 1);
    }

    #[test]
    fn groups_are_deterministic() {
        // 顺序必须稳定，否则同一批数据在不同运行里产出不同输出
        let mut l = SharedLedger::new();
        l.register("z", &[file(1, 100, 2, 10)]);
        l.register("a", &[file(1, 100, 2, 10)]);
        let g1 = l.shared_groups();
        let g2 = l.shared_groups();
        assert_eq!(g1, g2);
        assert_eq!(g1[0][0], "a", "组内成员按字母序");
    }
}
