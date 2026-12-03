package com.olegg90.bookreader

import android.os.Bundle
import android.view.KeyEvent
import android.view.MotionEvent
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
  }

  /** Volume keys turn pages while a book is open, when the setting is on. */
  override fun dispatchKeyEvent(event: KeyEvent): Boolean {
    if (SystemPlugin.instance?.volumeKey(event) == true) return true
    return super.dispatchKeyEvent(event)
  }

  /** A finger moved up or down the left side sets the brightness while a book is open, when the setting is on. */
  override fun dispatchTouchEvent(event: MotionEvent): Boolean {
    if (SystemPlugin.instance?.brightness?.touched(event) { super.dispatchTouchEvent(it) } == true) return true
    return super.dispatchTouchEvent(event)
  }
}
