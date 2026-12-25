/* Print every app in the Xfce applications menu the way the Xfce app menu,
 * Whisker Menu and xfce4-appfinder see it (garcon), one per line:
 *   <name>\t<desktop id>\t<command>
 * Build: gcc menu-dump.c $(pkg-config --cflags --libs garcon-1) -o menu-dump */
#include <garcon/garcon.h>
#include <stdio.h>

static void walk(GarconMenu *menu) {
  GList *items = garcon_menu_get_elements(menu);
  for (GList *l = items; l; l = l->next) {
    if (GARCON_IS_MENU(l->data)) {
      walk(GARCON_MENU(l->data));
    } else if (GARCON_IS_MENU_ITEM(l->data)) {
      GarconMenuItem *it = GARCON_MENU_ITEM(l->data);
      if (!garcon_menu_element_get_visible(GARCON_MENU_ELEMENT(it))) continue;
      printf("%s\t%s\t%s\n", garcon_menu_item_get_name(it) ? garcon_menu_item_get_name(it) : "",
             garcon_menu_item_get_desktop_id(it) ? garcon_menu_item_get_desktop_id(it) : "",
             garcon_menu_item_get_command(it) ? garcon_menu_item_get_command(it) : "");
    }
  }
  g_list_free(items);
}

int main(void) {
  GError *err = NULL;
  garcon_set_environment("XFCE");
  GarconMenu *menu = garcon_menu_new_applications();
  if (!garcon_menu_load(menu, NULL, &err)) {
    fprintf(stderr, "garcon: %s\n", err ? err->message : "load failed");
    return 2;
  }
  walk(menu);
  return 0;
}
