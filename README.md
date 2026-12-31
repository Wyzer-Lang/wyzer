# Wyzer Programming Language
<table align="right">
  <tr>
    <td align="center", width="200">
      <img src="https://raw.githubusercontent.com/Wyzer-Lang/website/eea5a5512fa4b044fb049190307594c95952486b/icon.svg" alt="Wyzer Logo" width="140" />
      <br />
      <sub><b>
        Wyzer's Logo resembling a W combined with square brackets and ^ which resembles power
      </b></sub>
    </td>
  </tr>
</table>

<div align="left"> 

Wyzer is a statically typed, compiled, resource-oriented programming language with integrated distributed safety via choreographic programming and SORM.

![GitHub License](https://img.shields.io/github/license/wyzer-lang/wyzer)
![GitHub Repo stars](https://img.shields.io/github/stars/wyzer-lang/wyzer)
![GitHub forks](https://img.shields.io/github/forks/wyzer-lang/wyzer)
![GitHub watchers](https://img.shields.io/github/watchers/wyzer-lang/wyzer)
![GitHub Created At](https://img.shields.io/github/created-at/wyzer-lang/wyzer)

</div>

<br>
<br> 

## SORM
Static Ownership Resolution Model (SORM) is a memory model that is used in Wyzer to provide memory safety and distributed deadlock safety. Now what is SORM? SORM is a region-based memory management model. Under this every value basically is allocated inside a specific memory region owned by a single parent object, which allows the entire region to be freed in a single step when the owner is destroyed. By using automated static placement rules alongside minimal annotations for shared sibling values, SORM should gurantee memory safety at compile time while eliminating runtime overhead of a garbage collector or reference counting.

## What is choreographic programming?
This is for those who think it's a buzz word, let me tell you this has existed before LLMs became famous but has only ever remained in academia mostly, and Wyzer brings it to a general purpose programming language from the goal of making it available at mainstream level.

Choreographic Programming is a distributed-systems programming paradigm developed by Fabrizio Montesi, where you write the entire interaction protocol of multiple participants in one place as a choreography and a compiler automatically projects it into endpoint code for each node.

Instead of manually and painfully hand coding separate `send` and `receive` loops on every service and hoping they stay in sync, you express the communication as a single global flow.

## Goals of the research (SORM memory model)
- memory safety which is established at compile time
- distributed deadlock safety, protocol agreement and cross-service correctness
- ease of use, somewhat close to reference counting or a garbage collector
- low runtime cost
- safe metaprogramming

## TODOS
Look into [TODO.MD](https://github.com/Wyzer-Lang/wyzer/edit/rewrite-unstable/TODO.md)


Community: Join our Discord server: https://discord.gg/RhpPhkTrVu

