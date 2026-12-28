# 0005 · Deny unqualified capabilities

The local template admits a closed set of fixture capabilities. It has no host
execution, filesystem, network or secret access. A missing capability rejects
the entire request. Add a broker and a negative test before extending access.
Withdraw the affected template revision if its qualification fails.
