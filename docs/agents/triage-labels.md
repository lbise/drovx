# Triage Labels

The skills speak in terms of five canonical triage roles. This file maps those roles to the actual label strings used in this repo's issue tracker.

| Label in mattpocock/skills | Label in our tracker | Meaning                                  |
| -------------------------- | -------------------- | ---------------------------------------- |
| `needs-triage`             | `needs-triage`       | Maintainer needs to evaluate this issue  |
| `needs-info`               | `needs-info`         | Waiting on reporter for more information |
| `ready-for-agent`          | `ready-for-agent`    | Fully specified, ready for an AFK agent  |
| `ready-for-human`          | `ready-for-human`    | Requires human implementation            |
| `wontfix`                  | `wontfix`            | Will not be actioned                     |

When a skill mentions a role (e.g. "apply the AFK-ready triage label"), use the corresponding label string from this table.

## Local integration (separate from readiness and priority)

- `merge:manual` — Leo validates the exact reviewed commit before local integration. This is also the default without a label, with conflicting labels or when permission is uncertain.
- `merge:auto` — Leo opts a ticket into automatic **local** integration, subject to [the workflow gates](workflow.md#merge-policy). Suitable for bounded changes with fully automated evidence, such as docs, additional tests and reproducible bug fixes.

Only Leo grants automatic eligibility. Agents can recommend a label during triage, never add it or remove a restriction.
