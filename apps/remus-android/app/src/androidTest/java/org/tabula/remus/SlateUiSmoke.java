package org.tabula.remus;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.concurrent.atomic.AtomicReference;

final class SlateUiSmoke {
    static String run(Instrumentation instrumentation) {
        Context context = instrumentation.getTargetContext();
        Activity activity = null;
        try {
            SlateContactOrderTest.verify();
            activity = instrumentation.startActivitySync(new Intent(context, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity screen = activity;
            instrumentation.waitForIdleSync();
            AtomicReference<Throwable> failure = new AtomicReference<>();
            instrumentation.runOnMainSync(() -> {
                try {
                    check(screen, context);
                } catch (AssertionError | RuntimeException error) {
                    failure.set(error);
                }
            });
            if (failure.get() != null) throw new AssertionError("UI check failed: " + failure.get(), failure.get());
            return "PASS: Slate track, search, swipe, social composer, settings and secure window";
        } catch (Exception | AssertionError error) {
            return "FAIL: Slate UI: " + error;
        } finally {
            if (activity != null) instrumentation.runOnMainSync(activity::finish);
        }
    }

    private static void check(Activity screen, Context context) {
        View root = screen.getWindow().getDecorView();
        if ((screen.getWindow().getAttributes().flags & WindowManager.LayoutParams.FLAG_SECURE) == 0) {
            throw new AssertionError("Secure window flag was lost");
        }
        Button contacts = button(root, context.getString(R.string.contacts_tab));
        if (!contacts.isSelected() || contacts.getCurrentTextColor() != Color.rgb(236, 234, 228)) {
            throw new AssertionError("Contacts track is not selected with Slate ink");
        }
        EditText search = input(root, context.getString(R.string.search_contacts));
        search.setText("zzzz-nonexistent-remus-contact-zzzz");
        if (!visibleText(root, context.getString(R.string.no_search_results))
                && !visibleText(root, context.getString(R.string.no_contacts))) {
            throw new AssertionError("Contact search did not filter the list");
        }
        search.setText("");
        button(root, context.getString(R.string.messages_tab)).performClick();
        if (!button(root, context.getString(R.string.new_message)).isShown()) {
            throw new AssertionError("Message action bar was not shown");
        }
        swipe(screen, context, false);
        if (!button(root, context.getString(R.string.calls_tab)).isSelected()
                || !button(root, context.getString(R.string.new_call)).isShown()) {
            throw new AssertionError("Horizontal swipe did not open calls");
        }
        button(root, context.getString(R.string.contacts_tab)).performClick();
        swipe(screen, context, false);
        checkSocial(root, context);
        swipe(screen, context, true);
        if (!contacts.isSelected() || !button(root, context.getString(R.string.new_contact)).isShown()) {
            throw new AssertionError("Swipe back from social did not open contacts");
        }
        button(root, context.getString(R.string.social_tab)).performClick();
        checkSocial(root, context);
        button(root, context.getString(R.string.settings)).performClick();
        if (!button(root, context.getString(R.string.show_advanced)).isShown()) {
            throw new AssertionError("Settings anchor did not open settings");
        }
        button(root, context.getString(R.string.contacts_tab)).performClick();
        if (!button(root, context.getString(R.string.invite_contact)).isShown()) {
            throw new AssertionError("Contact invitation action was lost");
        }
    }

    private static void checkSocial(View root, Context context) {
        if (!button(root, context.getString(R.string.social_tab)).isSelected()
                || button(root, context.getString(R.string.new_contact)).isShown()) {
            throw new AssertionError("Social tab did not hide the contact action");
        }
        ViewGroup content = (ViewGroup) visibleScroll(root).getChildAt(0);
        int visiblePanels = 0;
        for (int i = 0; i < content.getChildCount(); i++) {
            View child = content.getChildAt(i);
            if (child.getVisibility() != View.VISIBLE) continue;
            visiblePanels++;
            if (!(child instanceof ViewGroup)) throw new AssertionError("Invalid social panel");
        }
        if (visiblePanels != 1) throw new AssertionError("Social panel is not visible");
        if (!button(root, context.getString(R.string.social_publish)).isShown()
                || !input(root, context.getString(R.string.social_hint)).isShown()
                || !visibleText(root, context.getString(R.string.social_notice))) {
            throw new AssertionError("Social composer or delivery notice is missing");
        }
    }

    private static void swipe(Activity screen, Context context, boolean right) {
        ScrollView scroll = visibleScroll(screen.getWindow().getDecorView());
        int[] location = new int[2];
        scroll.getLocationOnScreen(location);
        float x = location[0] + scroll.getWidth() * (right ? 0.25f : 0.75f);
        float y = location[1] + scroll.getHeight() * 0.5f;
        float distance = Math.min(scroll.getWidth() * 0.5f,
            120 * context.getResources().getDisplayMetrics().density);
        if (!right) distance = -distance;
        long now = SystemClock.uptimeMillis();
        touch(screen, now, now, MotionEvent.ACTION_DOWN, x, y);
        touch(screen, now, now + 30, MotionEvent.ACTION_MOVE, x + distance / 2, y);
        touch(screen, now, now + 60, MotionEvent.ACTION_UP, x + distance, y);
    }

    private static void touch(Activity activity, long down, long when, int action, float x, float y) {
        MotionEvent event = MotionEvent.obtain(down, when, action, x, y, 0);
        try {
            activity.dispatchTouchEvent(event);
        } finally {
            event.recycle();
        }
    }

    private static Button button(View view, String text) {
        View found = find(view, Button.class, text);
        if (found == null) throw new AssertionError("Expected button is missing");
        return (Button) found;
    }

    private static EditText input(View view, String hint) {
        if (view instanceof EditText && view.isShown()
                && hint.contentEquals(((EditText) view).getHint())) return (EditText) view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                EditText found = inputOrNull(group.getChildAt(i), hint);
                if (found != null) return found;
            }
        }
        throw new AssertionError("Expected search field is missing");
    }

    private static EditText inputOrNull(View view, String hint) {
        if (view instanceof EditText && view.isShown()
                && hint.contentEquals(((EditText) view).getHint())) return (EditText) view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                EditText found = inputOrNull(group.getChildAt(i), hint);
                if (found != null) return found;
            }
        }
        return null;
    }

    private static ScrollView visibleScroll(View view) {
        if (view instanceof ScrollView && view.isShown()) return (ScrollView) view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                ScrollView found = findScroll(group.getChildAt(i));
                if (found != null) return found;
            }
        }
        throw new AssertionError("Content area is missing");
    }

    private static ScrollView findScroll(View view) {
        if (view instanceof ScrollView && view.isShown()) return (ScrollView) view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                ScrollView found = findScroll(group.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }

    private static boolean visibleText(View root, String text) {
        View result = find(root, TextView.class, text);
        return result != null && result.isShown();
    }

    private static View find(View view, Class<? extends TextView> type, String text) {
        if (type.isInstance(view) && text.contentEquals(((TextView) view).getText())) return view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                View found = find(group.getChildAt(i), type, text);
                if (found != null) return found;
            }
        }
        return null;
    }

    private SlateUiSmoke() {}
}
