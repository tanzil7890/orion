# 0004 · Reconcile desired and observed state

Accept desired changes with a version precondition. Increment generation only
for intent changes and resource version for any observable update. A fence
identifies ownership. Reject old observations, even after deletion. Record
uncertain effects on a running operation and inspect before retrying. Roll back
transition changes with their fixtures while there is no persistent state.
