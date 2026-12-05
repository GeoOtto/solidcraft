//! A design can save `manufacture`: its machining (CAM) program in the shared CAM model's JSON
//! (`solidcraft-cam-model`): `model_version`, the tools the program uses (`tools`, each with its
//! holder and feeds-and-speeds presets), the machines (`machines`) and the setups (`setups`, each
//! with its op number, work coordinate system, stock, part and fixture bodies by name, and its
//! operations in order). The Manufacture commands (`cam.*`) make and edit it. An older design has
//! none and opens unchanged, so nothing is rewritten. The last release does not know the key: it
//! opens a design that has it with a warning about the newer format, builds everything, and keeps
//! `manufacture` when it saves.
