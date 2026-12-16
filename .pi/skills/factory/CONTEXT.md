# Factory

A run turns a bounded set of tickets into independently reviewed changes.

## Language

**Flight Control** (Control): The single agent responsible for scheduling and coordinating a run on behalf of the operator.
_Avoid_: Chief, manager

**Pilot**: An agent assigned one ticket in its own worktree. A Pilot never selects its next assignment.
_Avoid_: Worker

**Slot**: Capacity for one ticket, held until the reviewed change is merged and verified or the operator abandons it. Finishing a Pilot session does not free a slot.

**Reviewer**: A fresh agent assessing one Pilot's change without modifying it. A review is not the operator's permission to integrate.
