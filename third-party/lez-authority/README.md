# LEZ authority slot source copy

Launchpad copies the [slot](https://github.com/mmlado/lez-authority/blob/07194421bc8d1c09ac641275878808a57245bb9d/core/src/slot.rs) and its [errors](https://github.com/mmlado/lez-authority/blob/07194421bc8d1c09ac641275878808a57245bb9d/core/src/error.rs) from [mmlado/lez-authority at `07194421`](https://github.com/mmlado/lez-authority/tree/07194421bc8d1c09ac641275878808a57245bb9d). The local `lez-authority-core` crate keeps the slot operations and stored format. It omits the upstream engine, Admin program, macros, and samples. The [compat suite](../../packages/lez-compat/core/tests/authority_slot.rs) keeps selected [upstream slot tests](https://github.com/mmlado/lez-authority/blob/07194421bc8d1c09ac641275878808a57245bb9d/core/src/tests.rs).

The copy uses LEZ v0.4.1 at `347821138182b9daf09b5a8472ef003d959f51b2`. Launchpad's [Role Authority](../../docs/adr/0006-namespaces-and-authority.md) uses a separate slot for each Namespace Admin and Creator role. Launchpad keeps its own role addresses, consent, and grant checks.

Copyright (c) 2026 mmlado. The upstream [MIT](LICENSE-MIT) and [Apache 2.0](LICENSE-APACHE2) license texts are unchanged.
