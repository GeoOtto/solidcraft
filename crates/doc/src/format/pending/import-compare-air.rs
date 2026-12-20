//! A rebuilt operation's kept compare with its original
//! (`manufacture.setups[].operations[].imported.compared`) can now say where the two cuts differ
//! only in air, above the stock the operations before it leave (`in_air`, with the most they
//! differ there, where, and the XY box holding it all), and why air could not be told apart
//! (`air_not_known`). An older design has neither and opens unchanged; its compare's key no longer
//! matches, so the operation reads "not yet compared" until compared again. The last release does
//! not know the fields: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
