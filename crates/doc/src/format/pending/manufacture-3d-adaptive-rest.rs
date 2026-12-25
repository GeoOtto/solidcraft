//! A 3D Adaptive operation can carry `"rest": true`: it cuts only where the operations and setups
//! before it left material (the simulation's conservative in-process stock). A saved operation
//! without the key reads `rest` off, so it clears everything inside its boundary as it did when
//! saved; `true` is written and read back as it is (cam-model `operation` tests). A new operation
//! starts with it on. The last release does not know the key: it warns about the newer format,
//! opens the design, and keeps `manufacture` as it was read when it saves.
