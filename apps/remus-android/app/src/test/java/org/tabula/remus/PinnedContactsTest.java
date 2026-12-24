package org.tabula.remus;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertThrows;
import static org.junit.Assert.assertTrue;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import org.junit.Test;

public class PinnedContactsTest {
    @Test public void pinsUpToThreeAndAllowsReplacement() throws Exception {
        JSONArray contacts = new JSONArray();
        for (int i = 0; i < 4; i++) {
            contacts.put(new JSONObject().put("key", "key" + i).put("alias", "Name " + i));
        }
        for (int i = 0; i < 3; i++) assertTrue(PinnedContacts.setPinned(contacts, "key" + i, true));
        assertTrue(PinnedContacts.setPinned(contacts, "key0", true));
        assertFalse(PinnedContacts.setPinned(contacts, "key3", true));
        assertFalse(contacts.getJSONObject(3).optBoolean("pinned", false));
        assertTrue(PinnedContacts.setPinned(contacts, "key1", false));
        assertTrue(PinnedContacts.setPinned(contacts, "key3", true));
        assertFalse(contacts.getJSONObject(1).getBoolean("pinned"));
        assertTrue(contacts.getJSONObject(3).getBoolean("pinned"));
        assertThrows(JSONException.class, () -> PinnedContacts.setPinned(contacts, "missing", true));
    }

    @Test public void editingPreservesPinAndOtherContactFields() throws Exception {
        JSONArray contacts = new JSONArray().put(new JSONObject()
            .put("key", "key0").put("alias", "Before").put("pinned", true).put("other", "kept"));
        PinnedContacts.saveContact(contacts, 0, "After", "key0");
        JSONObject edited = contacts.getJSONObject(0);
        assertEquals("After", edited.getString("alias"));
        assertTrue(edited.getBoolean("pinned"));
        assertEquals("kept", edited.getString("other"));
        PinnedContacts.saveContact(contacts, -1, "New", "key1");
        assertFalse(contacts.getJSONObject(1).optBoolean("pinned", false));
    }
}
