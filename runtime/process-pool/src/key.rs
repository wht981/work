//! 兼容键：描述一份实例使用权的兼容条件。
//! 池按兼容键合并启动与分配，不解析键内的业务含义。
use handoff::Config;

/// 共享意愿。无法证明兼容的配置一律用 `Exclusive`，fail-closed 另开实例。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sharing {
    /// 字段完全相同的键可以共享同一实例。
    Shareable,
    /// 永不与其他使用权共享实例（未知或无法核实兼容性的配置）。
    Exclusive,
}

/// 实例兼容键。档案、账户、协议版本、命令、启动参数、环境范围与
/// 工作位置任一不同即不兼容，分配到不同实例。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LeaseKey {
    pub account: String,
    pub profile: String,
    /// 协议版本，由适配器侧（#16）给出。
    pub protocol: String,
    /// 可执行命令。
    pub program: String,
    /// 启动参数。
    pub args: Vec<String>,
    /// 环境范围：仅列入本键的变量参与兼容判定与注入，按键名排序。
    pub env: Vec<(String, String)>,
    /// 工作位置范围，空串表示不切换目录。
    pub work_dir: String,
    pub sharing: Sharing,
}

impl LeaseKey {
    pub fn shareable(account: &str, profile: &str, program: &str) -> Self {
        Self::build(account, profile, program, Sharing::Shareable)
    }

    pub fn isolated(account: &str, profile: &str, program: &str) -> Self {
        Self::build(account, profile, program, Sharing::Exclusive)
    }

    fn build(account: &str, profile: &str, program: &str, sharing: Sharing) -> Self {
        LeaseKey {
            account: account.to_string(),
            profile: profile.to_string(),
            protocol: String::new(),
            program: program.to_string(),
            args: Vec::new(),
            env: Vec::new(),
            work_dir: String::new(),
            sharing,
        }
    }

    /// 排序环境范围并返回自身，保证等价配置得到相等的键。
    pub fn normalized(mut self) -> Self {
        // 同名项保持原顺序，不能用排序改变命令最终拿到的值。
        self.env.sort_by(|a, b| a.0.cmp(&b.0));
        self
    }

    /// 与申请时的索引一致，环境变量排列顺序不影响兼容性。
    pub fn compatible_with(&self, other: &LeaseKey) -> bool {
        self.sharing == Sharing::Shareable
            && self.clone().normalized() == other.clone().normalized()
    }
}

impl From<Config> for LeaseKey {
    fn from(config: Config) -> Self {
        LeaseKey {
            account: config.account,
            profile: config.profile,
            protocol: String::new(),
            program: config.launch,
            args: Vec::new(),
            env: Vec::new(),
            work_dir: String::new(),
            sharing: Sharing::Shareable,
        }
    }
}
