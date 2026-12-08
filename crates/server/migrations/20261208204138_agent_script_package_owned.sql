-- A saved script an Agent package declared. GitHub source sync owns these:
-- a pull-only source refuses local edits to them and archives one the
-- repository removed; scripts the agent saved itself stay local.
ALTER TABLE agent_scripts ADD COLUMN package_owned BOOLEAN NOT NULL DEFAULT FALSE;
