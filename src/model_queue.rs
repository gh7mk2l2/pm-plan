//! 按模型排队限流（2026-12-13）：全局按模型名信号量。
//! 配置：环境变量 MODEL_QUEUE_LIMITS，格式 model=并发数:最长等待秒，多条逗号分隔。
//! 未配置的模型不限流；env 未设时默认 deepseek-v4.1-flash-1017=4:180。
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[derive(Debug)]
pub struct ModelQueue {
    limits: HashMap<String, (Arc<Semaphore>, usize, Duration)>,
}

impl ModelQueue {
    /// 解析 "model=并发:等待秒,..."；空/非法条目跳过。None -> 默认 deepseek-v4.1-flash-1017=4:180。
    pub fn parse(spec: Option<&str>) -> Self {
        let raw = match spec {
            Some(value) if !value.trim().is_empty() => value.to_string(),
            _ => "deepseek-v4.1-flash-1017=4:180".to_string(),
        };
        let mut limits = HashMap::new();
        for entry in raw.split(',') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let Some((model, rest)) = entry.split_once('=') else {
                continue;
            };
            let model = model.trim().to_string();
            if model.is_empty() {
                continue;
            }
            let Some((conc, wait)) = rest.split_once(':') else {
                continue;
            };
            let (Ok(concurrency), Ok(wait_secs)) = (conc.trim().parse::<usize>(), wait.trim().parse::<u64>()) else {
                continue;
            };
            if concurrency == 0 {
                continue;
            }
            limits.insert(
                model,
                (Arc::new(Semaphore::new(concurrency)), concurrency, Duration::from_secs(wait_secs.max(1))),
            );
        }
        Self { limits }
    }

    /// 排队获取许可；模型未配置限流返回 None。超时返回 Err(等待秒数)。
    pub async fn acquire(
        &self,
        model: &str,
    ) -> Result<Option<(OwnedSemaphorePermit, Instant, usize)>, u64> {
        let Some((sem, capacity, wait_limit)) = self.limits.get(model) else {
            return Ok(None);
        };
        let queued = capacity.saturating_sub(sem.available_permits());
        let started = Instant::now();
        match tokio::time::timeout(*wait_limit, sem.clone().acquire_owned()).await {
            Ok(Ok(permit)) => {
                let waited_ms = started.elapsed().as_millis() as u64;
                if waited_ms > 100 {
                    tracing::info!(
                        model = %model,
                        waited_ms,
                        queued,
                        "model queue permit acquired after waiting"
                    );
                }
                Ok(Some((permit, started, queued)))
            }
            Ok(Err(_)) => Err(0), // 信号量关闭（不会发生）
            Err(_) => {
                tracing::warn!(model = %model, queued, wait_limit = wait_limit.as_secs(), "model queue timeout");
                Err(wait_limit.as_secs())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn default_when_env_missing() {
        let q = ModelQueue::parse(None);
        assert!(q.limits.contains_key("deepseek-v4.1-flash-1017"));
        let (sem, capacity, wait) = q.limits.get("deepseek-v4.1-flash-1017").unwrap();
        assert_eq!(*capacity, 4);
        assert_eq!(wait.as_secs(), 180);
        assert!(!q.limits.contains_key("glm-5.3"));
    }

    #[tokio::test]
    async fn parse_custom_and_invalid() {
        let q = ModelQueue::parse(Some("m-a=2:30,,m-b=bad:10,x=0:5,m-c=1:0"));
        assert_eq!(q.limits.len(), 2);
        assert!(q.limits.contains_key("m-a"));
        assert!(q.limits.contains_key("m-c")); // wait 0 -> clamp 到 1s
        assert!(!q.limits.contains_key("m-b") && !q.limits.contains_key("x"));
    }

    #[tokio::test]
    async fn unlimited_model_returns_none() {
        let q = ModelQueue::parse(Some("m-a=1:5"));
        let r = q.acquire("other-model").await.unwrap();
        assert!(r.is_none());
    }

    #[tokio::test]
    async fn queue_times_out_when_full() {
        let q = ModelQueue::parse(Some("m=1:1"));
        let (permit, _, _) = q.acquire("m").await.unwrap().unwrap();
        let started = std::time::Instant::now();
        let err = q.acquire("m").await.unwrap_err();
        assert_eq!(err, 1);
        assert!(started.elapsed().as_millis() >= 900);
        drop(permit);
        let again = q.acquire("m").await.unwrap();
        assert!(again.is_some());
    }
}
