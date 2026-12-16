package ch.smithery.amboss

import android.app.Activity
import android.content.ContextWrapper
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Test

/** Which activity Amboss shows a prompt on, over the stub framework's activities. */
class AmbossJniTest {
    // Scenario: a broadcast receiver woke the process – no screen –: Amboss
    // is made on the application's context, its capabilities read that
    // context, and no activity is there to show a prompt on. The user opens
    // the app: its activity attaches, and a prompt shows on it.
    @Test
    fun aProcessWithoutAScreenGetsItsActivityOnceOneAttaches() {
        val application = ContextWrapper(null)
        AmbossJni.init(application)
        AmbossJni.activity()?.let(AmbossJni::detach)

        assertSame(application, AmbossJni.context())
        assertNull(AmbossJni.activity())

        val screen = object : Activity() {}
        AmbossJni.attach(screen)
        assertSame(screen, AmbossJni.activity())
        AmbossJni.detach(screen)
    }

    // Scenario: the activity is made anew on a rotation: the new one attaches
    // before the old one is destroyed, and the old one's detach leaves the
    // new one on screen; the last one destroyed leaves none.
    @Test
    fun aDetachOfAnActivityNoLongerOnScreenKeepsTheOneThatIs() {
        val before = object : Activity() {}
        val after = object : Activity() {}
        AmbossJni.init(before)
        assertSame(before, AmbossJni.activity())

        AmbossJni.attach(after)
        AmbossJni.detach(before)
        assertSame(after, AmbossJni.activity())

        AmbossJni.detach(after)
        assertNull(AmbossJni.activity())
    }
}
