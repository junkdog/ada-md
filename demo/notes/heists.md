# Heists

What Ada has her eye on, with Neumann as the lookout. Back to [[index]].

| Target | Risk | Takes | Loot |
|---|---|--:|--:|
| the cheese drawer | high, it squeaks | 4 min (est.) | 350 g |
| a shrimp, unguarded | low | 2 s | 15 g |
| the Sunday roast | critical | 1 h, with naps | 1,200 g |
| someone's ice cream | medium | 30 s | 90 g |
| Neumann's dinner | low, he shares | 45 s (he helps) | 80 g |
| Total | | 1h 5m 17s | 1,735 g |

## Mitigation

If a human wakes up: `mitigation.js`, minified for a quick getaway.

```js
function distract(human){const props=["ribbon","glass","router"];for(const prop of props){if(human.looksAway())return prop;if(prop==="glass")stare(human,{blink:false});knock(prop,{off:"table"})}let meows=0;while(!human.looksAway()&&meows<9){meow();meows++}return meows}function blame(cat="Neumann"){const nap=naps.find(nap=>nap.end>Date.now());log.write(`${cat} did it`);if(!nap)log.write("Ada was asleep, ask anyone");return nap??{where:"south window",since:"noon"}}async function mitigate(heist){const human=await house.firstAwake();if(!human)return heist.loot;if(distract(human)===9){blame();hide("under the bed")}try{await sleep(600000);return await mitigate({...heist,risk:"low"})}catch(vet){hide("in the wardrobe");throw vet}finally{groom("as if nothing happened")}}
```
