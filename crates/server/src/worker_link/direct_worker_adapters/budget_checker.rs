use super::*;
pub(crate) struct DirectBudgetChecker {
    pub(crate) budget_service: Arc<BudgetService>,
    pub(crate) org_id: i64,
    pub(crate) agent_id: Option<String>,
}

pub(super) struct DirectProviderCredentialStore {
    pub(super) provider_resolver: Arc<ProviderResolverService>,
    pub(super) org_id: i64,
}

#[async_trait]
impl BudgetChecker for DirectBudgetChecker {
    async fn check_budgets(&self, session_id: &str) -> Result<BudgetToolResponse> {
        let all_budgets = self
            .budget_service
            .list_budgets_for_session_hierarchy(self.org_id, session_id, self.agent_id.as_deref())
            .await;

        if all_budgets.is_empty() {
            return Ok(BudgetToolResponse {
                steer: None,
                status: "no_budgets".to_string(),
                budgets: vec![],
                hint: Some(
                    "No budgets are configured for this session. You can proceed without budget constraints.".to_string(),
                ),
            });
        }

        let check = self
            .budget_service
            .check_budgets_for_session(self.org_id, session_id, self.agent_id.as_deref())
            .await;

        let budgets = all_budgets
            .into_iter()
            .map(|budget| {
                let percent_remaining = if budget.limit > 0.0 {
                    (budget.balance / budget.limit * 100.0).clamp(0.0, 100.0)
                } else {
                    100.0
                };

                BudgetSummary {
                    budget_id: Some(BudgetId::from_uuid(budget.id).to_string()),
                    currency: budget.currency,
                    limit: budget.limit,
                    balance: budget.balance,
                    soft_limit: budget.soft_limit,
                    percent_remaining: (percent_remaining * 10.0).round() / 10.0,
                    status: budget.status,
                }
            })
            .collect::<Vec<_>>();

        let status = match check.action.as_str() {
            "stop" => "exhausted",
            "pause" => "paused",
            "warn" => "warning",
            _ => "active",
        }
        .to_string();

        let hint = if status == "active" {
            let min_pct = budgets
                .iter()
                .map(|budget| budget.percent_remaining)
                .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                .unwrap_or(100.0);
            if min_pct < 50.0 {
                Some(format!(
                    "{min_pct}% of budget remaining. Consider prioritizing task completion."
                ))
            } else {
                Some(format!("{min_pct}% of budget remaining."))
            }
        } else {
            check.message.clone()
        };

        Ok(BudgetToolResponse {
            status,
            budgets,
            hint,
            steer: check.steer,
        })
    }
}
