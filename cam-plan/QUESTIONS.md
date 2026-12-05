# SolidCraft CAM: open questions for the ProShop project

The SolidCraft CAM work (roadmap: https://claude.ai/artifact/P8enKK6r651eznQwkAfk5V)
asks these questions. The ProShop project answers them under each question's **Answer:**
line and pushes the change to this branch (`cam` on GeoOtto/solidcraft). Leave a question
in place once it is answered, and add the date and who answered.

Already known from the ProShop machine schedule: 5-axis Haas UMC-750 (2020) and UMC-500 (2020);
verticals Haas VM-3 (2013), VM-3 (2017), VF-9 (2016), VM-6 (2018), VF-2SS (2021), SMM2SS (2022);
LATHE-01 and MILL-01.

## Q1. Fusion post processors
Which Fusion post (.cps file name and where it is kept) does each Haas machine use?
If possible, save a copy of each post into this branch under `cam-plan/posts/`.

**Answer:**

## Q2. UMC controls
Do the UMC-750 and the UMC-500 both run the Haas Next Generation Control, with TCPC/DWO
(G234 / G254) turned on? What rotary setup does each have (trunnion, platter)?

**Answer:**

## Q3. Older verticals
Is the 2013 VM-3 on the older (Classic) Haas control? Are any other machines on it?

**Answer:**

## Q4. Fusion machine definitions
Does Fusion have machine definitions for the UMC-750 and UMC-500 (the shop has a
"UMC-500 C Axis Platter" design)? Can they be exported (.mch) into `cam-plan/machines/`?

**Answer:**

## Q5. Strategies the shop uses
Which Fusion CAM strategies do the programmers use most (2D adaptive, pocket, contour,
3D adaptive, scallop, swarf, multi-axis contour, and so on)? Any never used?

**Answer:**
