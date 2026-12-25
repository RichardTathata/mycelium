## [2026-12-25] ingest | 3.0: one arguments digest, one assessment entry point

The pre-2.40.0 digest's API is gone (`deprecations.md` §264). `ExecutionAuthority::assess_arguments` is the one door for the
gateway, a provider and the agent's own wait. The review's plants showed no test covered the binding check at that wait;
`the_agents_wait_refuses_a_grant_bound_to_other_arguments` does now.
