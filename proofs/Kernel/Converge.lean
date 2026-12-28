import Kernel.Converge.Basic
import Kernel.Converge.Discards
import Kernel.Converge.Records
import Kernel.Converge.Ends
import Kernel.Converge.Writes
import Kernel.Converge.Slot
import Kernel.Converge.Halts

/-!
# The converge machine (docs/spec/deploy.md)

Theorems over the Aeneas translation of `gripsack_kernel::converge`. Each is
about one call of `step`: what the command it returns, and the state it
returns, imply about the state and the event it was given.

* `Kernel/Converge/Discards.lean`: `step_discards_only_known`
* `Kernel/Converge/Records.lean`: `step_records_before_leaving`
* `Kernel/Converge/Ends.lean`: `step_clears_after_sync`
* `Kernel/Converge/Writes.lean`: `step_writes_as_decided`
* `Kernel/Converge/Slot.lean`: `slot_spec`
* `Kernel/Converge/Halts.lean`: `run_halts`, `step_visits_each`
-/
