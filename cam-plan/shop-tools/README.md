# Shop tools

Small double-click tools for the shop PCs. They go in `K:\Millmold` beside "Install or Update Millmold Preview".

- **Make reference print.cmd** (with its `.ps1`): pick a part's STEP model; Millmold makes a reference print PDF beside it (`<part>_Rev_<rev>_Reference_Print.pdf`, from model names like `2-10865_3D_Model_Rev_A.stp`) and opens it. A name that is taken gets (2), (3): nothing is written over. Put the shop logo as `mmt-logo.png` beside it for the title block. Needs a Preview build that has the `reference-print` command.
