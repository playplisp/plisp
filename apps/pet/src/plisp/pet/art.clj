(ns plisp.pet.art
  "Pocket Pet's names, sprite ids (placeholders until the art pass) and menu text, as data
  (CRT1-T0; final for CRT1). Contract: apps/pet/CONTRACT.md §5, §6.")

(def names
  "The 64 names a pet can get at hatch (pet-app-mvp.md, \"Naming without letters\"): index
  (first (rand/int seed 64))."
  ["Mochi" "Pip" "Bean" "Tofu" "Nori" "Miso" "Kiwi" "Plum" "Fig" "Pea" "Bun" "Dot"
   "Ziggy" "Pixel" "Sprout" "Moss" "Fern" "Acorn" "Pebble" "Button" "Noodle" "Waffle" "Biscuit" "Taco"
   "Olive" "Pepper" "Ginger" "Basil" "Clover" "Maple" "Hazel" "Juniper" "Comet" "Nova" "Luna" "Sol"
   "Orbit" "Echo" "Blip" "Bloop" "Zuzu" "Lolo" "Momo" "Koko" "Nemo" "Bobo" "Dodo" "Gigi"
   "Rex" "Max" "Ivy" "Wren" "Robin" "Finch" "Lark" "Puff" "Fuzz" "Scoot" "Twig" "Lambda"
   "Cons" "Car" "Cdr" "Atom"])

(def species "Index (first (rand/int seed 2)) -> species." [:mote :pip])

(def heart "Full and empty heart, 6x7." {:full :pet/heart :empty :pet/heart-empty})

(def icons "Status bar and room icons, 6x7 (poop 7x7)."
  {:poop :pet/poop :sick :pet/sick :moon :pet/moon})

(defn creature
  "(creature species stage form frame) -> the sprite id of the pet, 16x16, e.g. :pet/mote-baby-0,
  :pet/pip-adult-bright-1. frame is 0 or 1 (the idle bob)."
  [species stage form frame]
  (keyword "pet" (str (name species) "-" (name stage) (when form (str "-" (name form))) "-" frame)))

(def egg "The egg sprite, 16x16; frames 0 and 1 wobble." [:pet/egg-0 :pet/egg-1])
(def stone "The headstone, 16x16." :pet/stone)

(def text-font :lcd5x7)
(def small-font "The status line on a tiny screen." :tiny)

(def labels
  "Menu labels (pet-app-mvp.md \"Menu tree and controls\", CRT1 scope)."
  {:feed "Feed" :meal "Meal" :snack "Snack" :play "Play" :peek "Peek" :clean "Clean" :care "Care"
   :medicine "Medicine" :lights-off "Lights off" :lights-on "Lights on" :friends "Friends"
   :info "Info" :status "Status" :memorial "Memorial" :bedtime "Bedtime" :new-egg "New egg"
   :back "Back" :root "Pet"})

(def short-labels
  "Labels longer than 8 characters, as the panel shows them (the panel fits 9 lcd5x7 characters)."
  {"Lights off" "Lamp off" "Lights on" "Lamp on"})
