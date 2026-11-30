-- application_collaboration_owner_purge
-- Collaboration belongs to the Application's organization. Identity/container
-- purges must remove its grants and work without blocking the existing cascades.
ALTER TABLE application_participants
    DROP CONSTRAINT application_participants_application_id_fkey,
    DROP CONSTRAINT application_participants_virtual_user_id_fkey,
    ADD FOREIGN KEY (application_id) REFERENCES applications(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (virtual_user_id) REFERENCES virtual_users(id) ON DELETE CASCADE;

ALTER TABLE application_agent_grants
    DROP CONSTRAINT application_agent_grants_application_id_participant_id_fkey,
    ADD FOREIGN KEY (application_id, participant_id)
        REFERENCES application_participants(application_id, id) ON DELETE CASCADE;

-- Retain an audit entry when only its operator or installation is erased.
ALTER TABLE application_access_audit
    DROP CONSTRAINT application_access_audit_application_id_fkey,
    DROP CONSTRAINT application_access_audit_participant_id_fkey,
    DROP CONSTRAINT application_access_audit_grant_id_fkey,
    DROP CONSTRAINT application_access_audit_actor_user_id_fkey,
    ADD FOREIGN KEY (application_id) REFERENCES applications(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (participant_id) REFERENCES application_participants(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (grant_id) REFERENCES application_agent_grants(id) ON DELETE SET NULL,
    ADD FOREIGN KEY (actor_user_id) REFERENCES users(id) ON DELETE SET NULL;

-- Rooms are shared organization data. Erasing their creator removes only the
-- creator pointer; the Application association and other participants remain.
ALTER TABLE application_rooms
    DROP CONSTRAINT application_rooms_room_id_fkey,
    DROP CONSTRAINT application_rooms_application_id_fkey,
    DROP CONSTRAINT application_rooms_application_id_creator_id_fkey,
    ADD FOREIGN KEY (room_id) REFERENCES rooms(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (application_id) REFERENCES applications(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (application_id, creator_id)
        REFERENCES application_participants(application_id, id) ON DELETE SET NULL (creator_id);

ALTER TABLE application_deliveries
    DROP CONSTRAINT application_deliveries_application_id_participant_id_fkey,
    DROP CONSTRAINT application_deliveries_room_id_fkey,
    DROP CONSTRAINT application_deliveries_message_id_fkey,
    ADD FOREIGN KEY (application_id, participant_id)
        REFERENCES application_participants(application_id, id) ON DELETE CASCADE,
    ADD FOREIGN KEY (room_id) REFERENCES rooms(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (message_id) REFERENCES room_messages(id) ON DELETE CASCADE;

ALTER TABLE application_room_wakes
    DROP CONSTRAINT application_room_wakes_message_id_fkey,
    DROP CONSTRAINT application_room_wakes_room_id_fkey,
    ADD FOREIGN KEY (message_id) REFERENCES room_messages(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (room_id) REFERENCES rooms(id) ON DELETE CASCADE;

ALTER TABLE application_room_wake_receipts
    DROP CONSTRAINT application_room_wake_receipts_message_id_fkey,
    DROP CONSTRAINT application_room_wake_receipts_member_id_fkey,
    ADD FOREIGN KEY (message_id) REFERENCES room_messages(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (member_id) REFERENCES room_members(id) ON DELETE CASCADE;

ALTER TABLE application_room_outbound
    DROP CONSTRAINT application_room_outbound_session_id_fkey,
    ADD FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE;
