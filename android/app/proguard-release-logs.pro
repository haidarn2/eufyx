# Release builds drop the app's debug, verbose and info logging (player, audio and 24/7 events): the phone's log is
# readable by other tools, and nothing in it is needed day to day. Warnings and errors stay. A release built
# debuggable to read the log (see CLAUDE.md) leaves this file out and keeps everything.
-assumenosideeffects class android.util.Log {
    public static int d(...);
    public static int v(...);
    public static int i(...);
}
