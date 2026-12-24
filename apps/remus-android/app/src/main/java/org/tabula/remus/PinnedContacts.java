package org.tabula.remus;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

final class PinnedContacts {
    static final int LIMIT = 3;

    static boolean setPinned(JSONArray contacts, String key, boolean pinned) throws JSONException {
        JSONObject selected = null;
        int count = 0;
        for (int i = 0; i < contacts.length(); i++) {
            JSONObject contact = contacts.getJSONObject(i);
            if (contact.optBoolean("pinned", false)) count++;
            if (key.equals(contact.getString("key"))) selected = contact;
        }
        if (selected == null) throw new JSONException("Contact no longer exists");
        if (pinned && !selected.optBoolean("pinned", false) && count >= LIMIT) return false;
        selected.put("pinned", pinned);
        return true;
    }

    static void saveContact(JSONArray contacts, int index, String alias, String key) throws JSONException {
        JSONObject contact = index < 0 ? new JSONObject() : contacts.getJSONObject(index);
        contact.put("alias", alias).put("key", key);
        if (index < 0) contacts.put(contact);
        else contacts.put(index, contact);
    }

    private PinnedContacts() {}
}
