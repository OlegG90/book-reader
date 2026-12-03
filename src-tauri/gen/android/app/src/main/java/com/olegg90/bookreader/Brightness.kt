package com.olegg90.bookreader

import android.app.Activity
import android.content.Context
import android.content.res.Resources
import android.provider.Settings
import android.view.MotionEvent
import android.view.ViewConfiguration
import android.view.WindowManager
import android.webkit.WebView
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlin.math.sqrt

/**
 * The screen's brightness while reading: a finger moved up or down the page's
 * left side changes it, for this app's window only (Android needs no
 * permission for that). Outside a book the phone's own brightness shows.
 *
 * Touches are read here, before the page gets them. A touch that starts on the
 * left side reaches the page at once, but its moves wait until it is clear
 * what it is: up or down takes the touch away from the page, anything else
 * (a tap, a page swipe, a long press that selects text) goes on as usual.
 * The page is asked whether nothing lies over the book, and shows the level
 * (see initBrightness in platform.ts). Everything runs on the UI thread.
 */
class Brightness(private val activity: Activity, private val webView: WebView) {

  private companion object {
    const val PREFS = "reading"
    const val LEVEL = "brightness"
    /** The part of the window's width, from the left, that the gesture works on. */
    const val SIDE = 0.15f
    /** The part of the window's height a finger covers from dark to bright. */
    const val TRAVEL = 0.7f
    /** A finger that moved less than this (dp) hasn't shown yet where it goes. */
    const val SLOP_DP = 16
    /** The top and bottom edges (dp) belong to the system's bars. */
    const val EDGE_DP = 48
    /** The darkest level; the book stays visible. */
    const val DARKEST = 0.01f
    /** How far below the darkest level a finger goes for the phone's own brightness. */
    const val BELOW = -0.1f
  }

  private enum class State { UNDECIDED, PAGE, BRIGHTNESS }

  /** One finger's touch that started on the left side. */
  private class Touch(val x: Float, val y: Float) {
    var state = State.UNDECIDED
    /** The page's answer: nothing lies over the book. Null until it comes. */
    var free: Boolean? = null
    var lastY = y
    /** Where the finger has brought the level, below zero for the phone's own. */
    var position = 0f
  }

  private val prefs = activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

  /** The reader's level, 0 to 1 as the eye sees it; null follows the phone. */
  private var level: Float? = if (prefs.contains(LEVEL)) prefs.getFloat(LEVEL, 1f) else null

  private var on = false
  private var touch: Touch? = null

  /** A book is open and the setting is on (or not): the reader's brightness, or the phone's. */
  fun turn(on: Boolean) {
    this.on = on
    apply()
  }

  /**
   * Called by MainActivity with every touch: true when it is not for the page.
   * `toPage` hands the page an event.
   */
  fun touched(event: MotionEvent, toPage: (MotionEvent) -> Unit): Boolean {
    if (event.actionMasked == MotionEvent.ACTION_DOWN) {
      touch = if (on && onSide(event)) Touch(event.x, event.y).also(::askPage) else null
      return false
    }
    val touch = touch ?: return false
    return when (event.actionMasked) {
      MotionEvent.ACTION_MOVE -> {
        if (touch.state == State.UNDECIDED) decide(touch, event, toPage)
        if (touch.state == State.BRIGHTNESS) move(touch, event.y)
        touch.state != State.PAGE
      }
      MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
        this.touch = null
        if (touch.state == State.BRIGHTNESS) save()
        touch.state == State.BRIGHTNESS
      }
      // A second finger: the page's, unless the first already sets the brightness.
      else -> {
        if (touch.state == State.UNDECIDED) touch.state = State.PAGE
        touch.state == State.BRIGHTNESS
      }
    }
  }

  private fun onSide(event: MotionEvent): Boolean {
    val window = activity.window.decorView
    val edge = dp(EDGE_DP)
    return event.x < window.width * SIDE && event.y > edge && event.y < window.height - edge
  }

  /** Asks the page whether nothing lies over the book; the answer comes while the finger starts to move. */
  private fun askPage(touch: Touch) {
    webView.evaluateJavascript("window.brightness?.free() === true") { touch.free = it == "true" }
  }

  /** Once the finger has moved far enough: up or down is for the brightness, the rest for the page. */
  private fun decide(touch: Touch, event: MotionEvent, toPage: (MotionEvent) -> Unit) {
    val dx = abs(event.x - touch.x)
    val dy = abs(event.y - touch.y)
    val held = event.eventTime - event.downTime >= ViewConfiguration.getLongPressTimeout()
    if (touch.free == false || held) touch.state = State.PAGE
    else if (hypot(dx, dy) < dp(SLOP_DP)) return
    else if (dy < 1.5f * dx) touch.state = State.PAGE
    else if (touch.free == true) {
      touch.state = State.BRIGHTNESS
      touch.lastY = event.y
      touch.position = level ?: phoneLevel()
      val cancel = MotionEvent.obtain(event).apply { action = MotionEvent.ACTION_CANCEL }
      toPage(cancel)
      cancel.recycle()
    }
  }

  /** Follows the finger: up is brighter, and past the darkest the phone's own brightness comes back. */
  private fun move(touch: Touch, y: Float) {
    val travel = activity.window.decorView.height * TRAVEL
    touch.position = (touch.position + (touch.lastY - y) / travel).coerceIn(BELOW, 1f)
    touch.lastY = y
    level = if (touch.position < 0) null else touch.position.coerceAtLeast(DARKEST)
    apply()
    webView.evaluateJavascript("window.brightness?.show(${level?.let { (it * 100).roundToInt() }})", null)
  }

  private fun save() {
    val level = level
    prefs.edit().apply { if (level == null) remove(LEVEL) else putFloat(LEVEL, level) }.apply()
  }

  /** The eye tells dark levels apart better than bright ones, so the screen gets the level squared. */
  private fun apply() {
    val brightness = level?.takeIf { on }?.let { it * it } ?: WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
    val window = activity.window
    if (window.attributes.screenBrightness == brightness) return
    window.attributes = window.attributes.apply { screenBrightness = brightness }
  }

  /** The phone's own brightness now, as a level, so the gesture starts from what the reader sees. */
  private fun phoneLevel(): Float {
    val now = Settings.System.getInt(activity.contentResolver, Settings.System.SCREEN_BRIGHTNESS, 128)
    // 255 on most phones; some count further.
    val system = Resources.getSystem()
    val id = system.getIdentifier("config_screenBrightnessSettingMaximum", "integer", "android")
    val max = if (id != 0) system.getInteger(id) else 255
    return sqrt(now.toFloat() / max).coerceIn(DARKEST, 1f)
  }

  private fun dp(value: Int) = value * activity.resources.displayMetrics.density
}
