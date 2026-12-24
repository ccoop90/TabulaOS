package org.tabula.remus;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.Arrays;

public final class SlateContactOrderTest {
    public static void main(String[] args) throws Exception {
        verify();
        System.out.println("PASS: contacts are displayed alphabetically");
    }

    static void verify() throws Exception {
        JSONArray contacts = new JSONArray()
            .put(new JSONObject().put("alias", "Zoe"))
            .put(new JSONObject().put("alias", "alex"))
            .put(new JSONObject().put("alias", "Bella"));
        if (!MainActivity.contactOrder(contacts).equals(Arrays.asList(1, 2, 0))) {
            throw new AssertionError("Contacts are not alphabetized");
        }
    }

    private SlateContactOrderTest() {}
}
