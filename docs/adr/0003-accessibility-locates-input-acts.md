# Accessibility locates, input acts

Status: accepted

UI Automation finds elements and checks results. Writing through it is unreliable: Excel reads back a value that never lands, and combo boxes ignore it. So actions use real input at the element's position, except for patterns `docs/agents/principles.md` lists as trusted, and every action is checked afterwards.
