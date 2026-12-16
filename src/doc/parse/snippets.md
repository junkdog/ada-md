# A heading with *emphasis*, `code` and a [link](a.md#b "title")

Setext
over two lines
===

Another
---

#no heading, ####### nor this
%
*a **b** c* __d _e_ f__ ***g*** ****h**** *i**j**k* _l_m_ n*o*p **q*r*s** *t _u* v_ ~~w~~ ~x~ ~~y z~~
%
*foo*bar**baz* **foo*bar** *(**foo**)* "*a*" a*"b"* snake_case_name __init__ 5*6*7 ** a ** * b *
%
`code` ``a ` b`` ` `` ` `a
%
\*not\* \_this\_ \`nor\` \\*that* \[x](y) \&amp; a\
b  
c
d
%
&amp; &copy; &#8212; &#x1F600; &nope; &NotEqualTilde; &AMP; &amp &#0; [a&amp;b](c&amp;d "e&quot;f")
%
[a](b) [a](<b c> 'd') [a](b (c)) [a]( b ) [a](b"c) [a](b c) [](d) [a [b](c) d](e) [a](b\)c) [a](b(c)d) [a]
(b)
%
![a *b* `c`](d.png "e") ![](f.png) [![g](h.png)](i) ![j ![k](l) m](n) ![o|100](p.png) ![q|20x30](r.png)
%
[a][b] [B][] [b] [c][d] [a][c d] ![a][b] [a] [b]: x

[b]: /url "the title"
[c   D]: <a b> 'over
two lines'
[b]: /second
[e]:
  f
not a [g]: definition
%
<https://a.b/c?d=e&f> <me@example.com> <not a link> <a:b> <mailto:x@y.z> <b>c</b> a<br>b<br/>c <!-- d --> e <?f?> <a
href="g">h</a> <i j='k' l=m n> <a href="x>y">z</a> </p > <1>
%
[[note]] [[note|alias]] [[note#Heading|*styled* alias]] [[a#^id]] ![[b]] ![[c.png]] ![[d.png|100x50]] [[]] [[e]f]] [[g]
%
$x^2$ $a$b$ $5 and $6, $1.14 effective ($11.80 list) $\alpha + \beta$ `$HOME` $a$1 b$ $ x$ $y $ \$z$ $$a$$
%
Before $$x = 1$$ after

$$
\frac{a}{b} + \sum_{i=0}^{n} i
$$

- item with $$y$$ in it
- $$z$$

$$\unknown{stuff}$$
%
==marked== a==b==c ==one *two* three== == not == ====four==== ==`code`== x == y
%
- a
- b
  - c

    d
  - e
* f
+ g
%
- a

- b
- c
%
1. one
2. two
   continued
10) ten
11) eleven

   not in it
%
- a
 - b
  - c
   - d
    - e
%
-    five spaces in
-
- after an empty one
-

  not in it
%
- [ ] open
- [x] done
- [X] done too
- [/] started
- [-] dropped
- [a] no status
- [x]no task
1. [ ] numbered
   - [x] inside
%
- a
continued lazily
  and not

  > quote in an item
  still quoted
  ```rust title="x"
  fn main() {}
  ```
      indented
%
> quote
lazy
> more
>
> - list
>   - inner
> > nested
> back

> another
%
> [!NOTE]
> A note.

> [!warning] With a *title*
> and a body

> [!tip]- folded
> x

> [!faq]+

> [!custom-kind] Named
> > [!bug] inner
> > b

> [!link](a) is none
%
```
fenced
  indented

```

~~~ rust
tilde ``` inside
~~~

  ```
  two in
    four
  ```

```` md
```
````

    indented
	a tab

    after a blank

```unclosed
to the end
%
a	tab	inside

-	a tab after the marker
	continued by a tab

		code in the item

>	quoted tab
>		code in the quote
%
| a | b | c |
|---|:-:|--:|
| 1 | `x|y` | a \| b |
| *em* | [l](u) | |
| short |
| one | two | three | four |
after

a | b
- | -
c | d

|x|
|-|

| no | delimiter |
%
* * *
***
 ---
_ _ _
--
%
<div>
*not markdown*

*markdown*
</div>

<!-- a comment -->

<pre>
a

b
</pre>
c

<custom-tag attr="x">
d

<?php
echo 1;
?>

text
<span>e</span>
%
A claim[^1], another[^long name], the first again[^1], none[^missing].

[^1]: The note.
[^long name]: With *markup*
    and a second paragraph:

    - a list

[^unused]: Never referred to.

After.
%
A paragraph. ^para-id

- item one ^item
  - child
- item two

^list-id

> quote

^quote-id

| a |
|---|
| b |

^table

not^one, nor \^this
also ^over two
%
#tag #nested/tag #123 #a1 a#b \#no #with-dash, (#paren) #unicode-é #üö `#code` [#link](x)
%
Text %%hidden%% shown %%over
lines%% on

%%
block
%%

`%%d` stays
%
- > - a
    b
  > c

  1. d
     > e
%
Hard  
break, soft
break\
and <br> tag

* a  
  b
%
# Heading #
## Two ##   
### `Code` ###x
#
# 	tabbed

Duplicate
=
Duplicate
=
%
Ünïcödé *wörd* „*quoted*“ 日本**語**です *一*、二 **「三」**四 a—*b*—c
%
[a]: b
[c]: d
text right after

- [e]: f
- [e] and [a]

> [g]: h

[g]
%
* a

  b


* c

text

1) d
%
+++ not front matter
a: b
+++
